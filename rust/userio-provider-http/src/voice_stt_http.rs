//! Fixed direct voice STT POST (plain or configured roots-only HTTPS), called only after existing
//! BackendConfig selects the exact endpoint and auth. No endpoint discovery,
//! credential acquisition, redirects, proxy choice, retries or public ingress.
use std::{error::Error, io::{self, BufRead, BufReader, Read}, time::Duration};

const MAX_RESPONSE: usize=16*1024*1024;
const MAX_EVENT: usize=1024*1024;
const MAX_WAV: usize=64*1024*1024+44;

#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub enum SttHttpError { InvalidRoute, InvalidRequest, Timeout, ConnectionReset, Transport, ResponseLimit, InvalidStream, IncompleteStream, InvalidAssetResponse }

pub struct SttResponse { pub status:u16, pub body:Vec<u8> }

#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub(crate) enum VoiceMethod { Post, Get }

pub(crate) struct FixedRequest<'a> {
    pub(crate) method:VoiceMethod,
    pub(crate) trust:&'a VoiceTrust,
    pub(crate) url:&'a str,
    pub(crate) key:&'a str,
    pub(crate) uid:Option<&'a str>,
    pub(crate) content_type:String,
    pub(crate) body:Vec<u8>,
    pub(crate) timeout:Duration,
}
trait Runner {
    fn post(&mut self,req:FixedRequest<'_>)->Result<SttResponse,SttHttpError>;
}

fn exact_http(raw:&str,scheme:&str)->bool {
    let Some((actual,rest))=raw.split_once("://") else { return false };
    if actual!=scheme { return false; }
    if raw.chars().any(|c|c.is_control()||c.is_whitespace()) || raw.contains('\\') || raw.contains('#') {
        return false;
    }
    let split=rest.find(['/', '?']).unwrap_or(rest.len());
    let authority=&rest[..split];
    if authority.is_empty() || authority.contains('@') { return false; }
    let Ok(url)=url::Url::parse(raw) else { return false };
    if url.scheme()!=scheme || !url.has_host() || !url.username().is_empty() || url.password().is_some() {
        return false;
    }
    let suffix=&rest[split..];
    let (path,query)=suffix.split_once('?').map_or((suffix,None),|(p,q)|(p,Some(q)));
    // Do not silently normalize an operator's route to a different target.
    url.path()==(if path.is_empty(){"/"}else{path}) && url.query()==query
}

pub(crate) enum VoiceTrust {
    PlainHttp,
    #[cfg(feature="semantic-custom-ca")]
    ConfiguredHttps(crate::semantic_tls_contract::ConfiguredCaTlsContext),
}

impl VoiceTrust {
    pub(crate) fn is_https(&self)->bool {
        match self {
            Self::PlainHttp=>false,
            #[cfg(feature="semantic-custom-ca")]
            Self::ConfiguredHttps(_)=>true,
        }
    }

    pub(crate) fn accepts(&self,raw:&str)->bool {
        exact_http(raw,if self.is_https(){"https"}else{"http"})
    }

    pub(crate) fn apply(&self,builder:ureq::AgentBuilder)->ureq::AgentBuilder {
        match self {
            Self::PlainHttp=>builder.https_only(false),
            #[cfg(feature="semantic-custom-ca")]
            Self::ConfiguredHttps(context)=>context.apply_to_ureq_builder(builder.https_only(true)),
        }
    }
}

pub(crate) fn voice_trust(raw:&str,ca:Option<&[u8]>)->Result<VoiceTrust,SttHttpError> {
    match ca {
        None if exact_http(raw,"http")=>Ok(VoiceTrust::PlainHttp),
        #[cfg(feature="semantic-custom-ca")]
        Some(bytes) if exact_http(raw,"https")=>{
            // The retained host caller proves same-open protected file-only
            // urllib trust. Reuse the pinned strict parser; never merge
            // system/webpki roots or substitute a custom verifier.
            let context=crate::semantic_tls_contract::configured_ca_tls_context(bytes)
                .map_err(|_|SttHttpError::InvalidRequest)?;
            Ok(VoiceTrust::ConfiguredHttps(context))
        }
        _=>Err(SttHttpError::InvalidRoute),
    }
}

fn valid_boundary(value:&str)->bool {
    value.strip_prefix("agentcall-").is_some_and(|suffix|
        suffix.len()==32 && suffix.bytes().all(|c|c.is_ascii_digit()||matches!(c,b'a'..=b'f')))
}

fn multipart(model:&str,language:&str,boundary:&str,wav:&[u8],stream:bool)->Vec<u8> {
    let mut result=Vec::new();
    let mut fields=vec![("model",model)];
    if stream { fields.push(("stream","true")); }
    fields.extend([("language",language),("response_format","json"),("vad_filter","true"),("cache","false")]);
    for (name,value) in fields {
        result.extend_from_slice(format!("--{boundary}\r\nContent-Disposition: form-data; name=\"{name}\"\r\n\r\n").as_bytes());
        result.extend_from_slice(value.as_bytes());
        result.extend_from_slice(b"\r\n");
    }
    result.extend_from_slice(format!("--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"call.wav\"\r\nContent-Type: audio/wav\r\n\r\n").as_bytes());
    result.extend_from_slice(wav);
    result.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
    result
}

fn make_request<'a>(url:&'a str,key:&'a str,model:&str,language:&str,boundary:&str,wav:&[u8],timeout:f64,
                    stream:bool,trust:&'a VoiceTrust)->Result<FixedRequest<'a>,SttHttpError> {
    if !trust.accepts(url) {
        return Err(SttHttpError::InvalidRoute);
    }
    let duration=Duration::try_from_secs_f64(timeout).map_err(|_|SttHttpError::InvalidRequest)?;
    if duration.is_zero() || !valid_boundary(boundary) || wav.len()>MAX_WAV
        || key.bytes().any(|byte| matches!(byte,0|b'\r'|b'\n')) {
        return Err(SttHttpError::InvalidRequest);
    }
    Ok(FixedRequest { method:VoiceMethod::Post,trust,url,key,uid:None,
        content_type:format!("multipart/form-data; boundary={boundary}"),
        body:multipart(model,language,boundary,wav,stream),timeout:duration })
}

fn post_with(url:&str,key:&str,model:&str,language:&str,boundary:&str,wav:&[u8],timeout:f64,
             ca:Option<&[u8]>,runner:&mut impl Runner)->Result<SttResponse,SttHttpError> {
    let trust=voice_trust(url,ca)?;
    runner.post(make_request(url,key,model,language,boundary,wav,timeout,false,&trust)?)
}

pub(crate) fn failure(error:&(dyn Error+'static))->SttHttpError {
    let mut current=Some(error);
    while let Some(cause)=current {
        if let Some(io)=cause.downcast_ref::<io::Error>() {
            match io.kind() {
                io::ErrorKind::TimedOut|io::ErrorKind::WouldBlock=>return SttHttpError::Timeout,
                // Exact OS reset only. Ureq's ConnectionAborted EOF may
                // represent a status line OR a later header, not proven
                // legacy RemoteDisconnected. Never infer a retry from it.
                io::ErrorKind::ConnectionReset=>return SttHttpError::ConnectionReset,
                _=>{}
            }
        }
        current=cause.source();
    }
    SttHttpError::Transport
}

fn request_failure(error:&(dyn Error+'static))->SttHttpError {
    // At request/send failure Ureq does not prove whether a reset occurred
    // during connect/write or while waiting for response headers. Legacy
    // urllib wraps the former in URLError, so only a reset from an already
    // received response body's Read is eligible for the raw-generation retry.
    match failure(error) {
        SttHttpError::ConnectionReset=>SttHttpError::Transport,
        other=>other,
    }
}

struct DirectRunner;
pub(crate) fn send_direct(req:FixedRequest<'_>)->Result<Result<ureq::Response,u16>,SttHttpError> {
        // Legacy urllib timeout applies to socket operations, not a new
        // overall call deadline. Fresh non-pooled request cannot be retried.
        let builder=ureq::AgentBuilder::new()
            .try_proxy_from_env(false)
            .timeout_connect(req.timeout).timeout_read(req.timeout).timeout_write(req.timeout)
            .max_idle_connections(0).max_idle_connections_per_host(0)
            .redirects(0).redirect_auth_headers(ureq::RedirectAuthHeaders::Never);
        let agent=req.trust.apply(builder).build();
        let mut request=match req.method {
            VoiceMethod::Post=>agent.post(req.url),
            VoiceMethod::Get=>agent.get(req.url),
        }.set("Accept-Encoding","identity");
        if !req.content_type.is_empty() {
            request=request.set("Content-Type",&req.content_type);
        }
        if !req.key.is_empty() {
            request=request.set("Authorization",&format!("Bearer {}",req.key));
        }
        if let Some(uid)=req.uid {
            request=request.set("x-tts-uid",uid);
        }
        let response=match req.method {
            VoiceMethod::Post=>request.send_bytes(&req.body),
            VoiceMethod::Get=>request.call(),
        };
        match response {
            Ok(response)=>Ok(Ok(response)),
            Err(ureq::Error::Status(status,_))=>Ok(Err(status)),
            Err(ureq::Error::Transport(error))=>Err(request_failure(&error)),
        }
}
pub(crate) fn read_voice_response(req:FixedRequest<'_>,limit:usize)->Result<SttResponse,SttHttpError> {
        let response=match send_direct(req)? {
            Ok(response)=>response,
            Err(status)=>return Ok(SttResponse { status,body:vec![] }),
        };
        let status=response.status();
        if !(200..300).contains(&status) {
            return Ok(SttResponse { status,body:vec![] });
        }
        let mut body=Vec::new();
        response.into_reader().take(limit as u64+1).read_to_end(&mut body)
            .map_err(|error|failure(&error))?;
        if body.len()>limit { return Err(SttHttpError::ResponseLimit); }
        Ok(SttResponse { status,body })
}
impl Runner for DirectRunner {
    fn post(&mut self,req:FixedRequest<'_>)->Result<SttResponse,SttHttpError> {
        read_voice_response(req,MAX_RESPONSE)
    }
}

pub fn post_stt_http(url:&str,key:&str,model:&str,language:&str,boundary:&str,wav:&[u8],timeout:f64,ca:Option<&[u8]>)
    ->Result<SttResponse,SttHttpError> {
    post_with(url,key,model,language,boundary,wav,timeout,ca,&mut DirectRunner)
}

#[derive(Debug,PartialEq,Eq)]
pub enum TranscriptEvent { Delta(String), Done(String) }

pub struct TranscriptStream {
    reader:Option<BufReader<Box<dyn Read+Send+Sync>>>,
    data:Vec<u8>,
    has_data:bool,
    bytes_read:usize,
}

impl TranscriptStream {
    fn new(reader:Box<dyn Read+Send+Sync>)->Self {
        Self { reader:Some(BufReader::new(reader)),data:Vec::new(),has_data:false,bytes_read:0 }
    }

    fn bounded_line(&mut self)->Result<Option<Vec<u8>>,SttHttpError> {
        let Some(reader)=self.reader.as_mut() else { return Ok(None) };
        let mut line=Vec::new();
        loop {
            let buffer=reader.fill_buf().map_err(|error|failure(&error))?;
            if buffer.is_empty() { return Ok(if line.is_empty(){None}else{Some(line)}); }
            let count=buffer.iter().position(|byte|*byte==b'\n').map_or(buffer.len(),|i|i+1);
            if line.len()+count>MAX_EVENT || self.bytes_read+count>MAX_RESPONSE {
                return Err(SttHttpError::ResponseLimit);
            }
            line.extend_from_slice(&buffer[..count]);
            let newline=buffer[count-1]==b'\n';
            reader.consume(count);
            self.bytes_read+=count;
            if newline { return Ok(Some(line)); }
        }
    }

    fn read_event(&mut self)->Result<TranscriptEvent,SttHttpError> {
        loop {
            let Some(mut line)=self.bounded_line()? else { return Err(SttHttpError::IncompleteStream) };
            while matches!(line.last().copied(),Some(b'\r'|b'\n')) { line.pop(); }
            if let Some(data)=line.strip_prefix(b"data:") {
                let start=data.iter().position(|byte|*byte!=b' ').unwrap_or(data.len());
                let data=&data[start..];
                if self.data.len()+(if self.has_data {1} else {0})+data.len()>MAX_EVENT {
                    return Err(SttHttpError::ResponseLimit);
                }
                if self.has_data { self.data.push(b'\n'); }
                self.data.extend_from_slice(data);
                self.has_data=true;
            }
            if !line.is_empty() || !self.has_data { continue; }
            let event:serde_json::Value=serde_json::from_slice(&self.data).map_err(|_|SttHttpError::InvalidStream)?;
            self.data.clear();
            self.has_data=false;
            return match event.get("type").and_then(serde_json::Value::as_str) {
                Some("transcript.text.delta")=>event.get("delta").and_then(serde_json::Value::as_str)
                    .map(|text|TranscriptEvent::Delta(text.to_owned())).ok_or(SttHttpError::InvalidStream),
                Some("transcript.text.done")=>event.get("text").and_then(serde_json::Value::as_str)
                    .map(|text|TranscriptEvent::Done(text.to_owned())).ok_or(SttHttpError::InvalidStream),
                _=>Err(SttHttpError::InvalidStream),
            };
        }
    }

    pub fn next_event(&mut self)->Result<Option<TranscriptEvent>,SttHttpError> {
        if self.reader.is_none() { return Ok(None); }
        let result=self.read_event();
        if result.is_err() || matches!(&result,Ok(TranscriptEvent::Done(_))) {
            self.close();
        }
        result.map(Some)
    }

    pub fn close(&mut self) {
        drop(self.reader.take());
        self.data.clear();
        self.has_data=false;
    }
}

pub struct SttStreamResponse { pub status:u16, pub stream:Option<TranscriptStream> }

trait StreamRunner {
    fn open(&mut self,req:FixedRequest<'_>)->Result<SttStreamResponse,SttHttpError>;
}
impl StreamRunner for DirectRunner {
    fn open(&mut self,req:FixedRequest<'_>)->Result<SttStreamResponse,SttHttpError> {
        let response=match send_direct(req)? {
            Ok(response)=>response,
            Err(status)=>return Ok(SttStreamResponse { status,stream:None }),
        };
        let status=response.status();
        if !(200..300).contains(&status) {
            return Ok(SttStreamResponse { status,stream:None });
        }
        Ok(SttStreamResponse { status,stream:Some(TranscriptStream::new(response.into_reader())) })
    }
}

fn open_with(url:&str,key:&str,model:&str,language:&str,boundary:&str,wav:&[u8],timeout:f64,
             ca:Option<&[u8]>,runner:&mut impl StreamRunner)->Result<SttStreamResponse,SttHttpError> {
    let trust=voice_trust(url,ca)?;
    runner.open(make_request(url,key,model,language,boundary,wav,timeout,true,&trust)?)
}

pub fn open_stt_http_stream(url:&str,key:&str,model:&str,language:&str,boundary:&str,wav:&[u8],timeout:f64,ca:Option<&[u8]>)
    ->Result<SttStreamResponse,SttHttpError> {
    open_with(url,key,model,language,boundary,wav,timeout,ca,&mut DirectRunner)
}

#[cfg(test)]
#[path = "voice_stt_http_tests.rs"]
mod tests;
