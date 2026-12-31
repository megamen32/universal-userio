//! Fixed direct non-streaming voice STT POST, called only after existing
//! BackendConfig selects the exact endpoint and auth. No endpoint discovery,
//! credential acquisition, redirects, proxy choice, retries or public ingress.
use std::{error::Error, io::{self, Read}, time::Duration};

const MAX_RESPONSE: usize=16*1024*1024;
const MAX_WAV: usize=64*1024*1024+44;

#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub enum SttHttpError { InvalidRoute, InvalidRequest, Timeout, Transport, ResponseLimit }

pub struct SttResponse { pub status:u16, pub body:Vec<u8> }

struct FixedRequest<'a> {
    url:&'a str,
    key:&'a str,
    content_type:String,
    body:Vec<u8>,
    timeout:Duration,
}
trait Runner {
    fn post(&mut self,req:FixedRequest<'_>)->Result<SttResponse,SttHttpError>;
}

fn direct_http(raw:&str)->bool {
    let Some(rest)=raw.strip_prefix("http://") else { return false };
    if raw.chars().any(|c|c.is_control()||c.is_whitespace()) || raw.contains('\\') || raw.contains('#') {
        return false;
    }
    let split=rest.find(['/', '?']).unwrap_or(rest.len());
    let authority=&rest[..split];
    if authority.is_empty() || authority.contains('@') { return false; }
    let Ok(url)=url::Url::parse(raw) else { return false };
    if url.scheme()!="http" || !url.has_host() || !url.username().is_empty() || url.password().is_some() {
        return false;
    }
    let suffix=&rest[split..];
    let (path,query)=suffix.split_once('?').map_or((suffix,None),|(p,q)|(p,Some(q)));
    // Do not silently normalize an operator's route to a different target.
    url.path()==(if path.is_empty(){"/"}else{path}) && url.query()==query
}

fn valid_boundary(value:&str)->bool {
    value.strip_prefix("agentcall-").is_some_and(|suffix|
        suffix.len()==32 && suffix.bytes().all(|c|c.is_ascii_digit()||matches!(c,b'a'..=b'f')))
}

fn multipart(model:&str,language:&str,boundary:&str,wav:&[u8])->Vec<u8> {
    let mut result=Vec::new();
    for (name,value) in [("model",model),("language",language),("response_format","json"),
                         ("vad_filter","true"),("cache","false")] {
        result.extend_from_slice(format!("--{boundary}\r\nContent-Disposition: form-data; name=\"{name}\"\r\n\r\n").as_bytes());
        result.extend_from_slice(value.as_bytes());
        result.extend_from_slice(b"\r\n");
    }
    result.extend_from_slice(format!("--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"call.wav\"\r\nContent-Type: audio/wav\r\n\r\n").as_bytes());
    result.extend_from_slice(wav);
    result.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
    result
}

fn post_with(url:&str,key:&str,model:&str,language:&str,boundary:&str,wav:&[u8],timeout:f64,
             runner:&mut impl Runner)->Result<SttResponse,SttHttpError> {
    if !direct_http(url) {
        return Err(SttHttpError::InvalidRoute);
    }
    let duration=Duration::try_from_secs_f64(timeout).map_err(|_|SttHttpError::InvalidRequest)?;
    if duration.is_zero() || !valid_boundary(boundary) || wav.len()>MAX_WAV
        || key.bytes().any(|byte| matches!(byte,0|b'\r'|b'\n')) {
        return Err(SttHttpError::InvalidRequest);
    }
    runner.post(FixedRequest { url,key,content_type:format!("multipart/form-data; boundary={boundary}"),
        body:multipart(model,language,boundary,wav),timeout:duration })
}

fn failure(error:&(dyn Error+'static))->SttHttpError {
    let mut current=Some(error);
    while let Some(cause)=current {
        if cause.downcast_ref::<io::Error>().is_some_and(|e|
            matches!(e.kind(),io::ErrorKind::TimedOut|io::ErrorKind::WouldBlock)) {
            return SttHttpError::Timeout;
        }
        current=cause.source();
    }
    SttHttpError::Transport
}

struct DirectRunner;
impl Runner for DirectRunner {
    fn post(&mut self,req:FixedRequest<'_>)->Result<SttResponse,SttHttpError> {
        // Legacy urllib timeout applies to socket operations, not a new
        // overall call deadline. Fresh non-pooled request cannot be retried.
        let agent=ureq::AgentBuilder::new()
            .try_proxy_from_env(false)
            .timeout_connect(req.timeout).timeout_read(req.timeout).timeout_write(req.timeout)
            .max_idle_connections(0).max_idle_connections_per_host(0)
            .redirects(0).redirect_auth_headers(ureq::RedirectAuthHeaders::Never)
            .build();
        let mut request=agent.post(req.url).set("Content-Type",&req.content_type).set("Accept-Encoding","identity");
        if !req.key.is_empty() {
            request=request.set("Authorization",&format!("Bearer {}",req.key));
        }
        let response=match request.send_bytes(&req.body) {
            Ok(response)=>response,
            Err(ureq::Error::Status(status,_))=>return Ok(SttResponse { status,body:vec![] }),
            Err(ureq::Error::Transport(error))=>return Err(failure(&error)),
        };
        let status=response.status();
        if !(200..300).contains(&status) {
            return Ok(SttResponse { status,body:vec![] });
        }
        let mut body=Vec::new();
        response.into_reader().take(MAX_RESPONSE as u64+1).read_to_end(&mut body)
            .map_err(|error|failure(&error))?;
        if body.len()>MAX_RESPONSE { return Err(SttHttpError::ResponseLimit); }
        Ok(SttResponse { status,body })
    }
}

pub fn post_stt_http(url:&str,key:&str,model:&str,language:&str,boundary:&str,wav:&[u8],timeout:f64)
    ->Result<SttResponse,SttHttpError> {
    post_with(url,key,model,language,boundary,wav,timeout,&mut DirectRunner)
}

#[cfg(test)]
#[path = "voice_stt_http_tests.rs"]
mod tests;
