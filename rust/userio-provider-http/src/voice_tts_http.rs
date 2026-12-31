//! Fixed direct warm and qwen-site TTS selected by the existing voice provider.
//! The existing host owns endpoint/engine/text/timeout and WAV validation.
use std::{io::Read,time::Duration};
use crate::voice_stt_http::{voice_trust,failure,send_direct,FixedRequest,SttHttpError,SttResponse,VoiceMethod};

const MAX_WAV_RESPONSE:usize=64*1024*1024+64*1024;
const MAX_SITE_JSON:usize=1024*1024;
const MAX_MINIMAX_JSON:usize=16*1024*1024;

fn quote_plus(value:&str)->String {
    const HEX:&[u8;16]=b"0123456789ABCDEF";
    let mut output=String::new();
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte,b'-'|b'_'|b'.'|b'~') {
            output.push(char::from(byte));
        } else if byte==b' ' {
            output.push('+');
        } else {
            output.push('%');
            output.push(char::from(HEX[usize::from(byte>>4)]));
            output.push(char::from(HEX[usize::from(byte&15)]));
        }
    }
    output
}

fn form(text:&str,engine:&str)->Vec<u8> {
    // Python quote_plus leaves ~ unescaped and escapes *, unlike WHATWG form
    // serializers. Preserve the existing UTF-8 bytes and field order exactly.
    format!("text={}&language=Russian&engine={}",quote_plus(text),quote_plus(engine)).into_bytes()
}
trait TtsRunner {
    fn request(&mut self,req:FixedRequest<'_>,limit:usize)->Result<SttResponse,SttHttpError>;
}

fn post_with(url:&str,text:&str,engine:&str,timeout:f64,ca:Option<&[u8]>,runner:&mut impl TtsRunner)
    ->Result<SttResponse,SttHttpError> {
    let trust=voice_trust(url,ca)?;
    let duration=Duration::try_from_secs_f64(timeout).map_err(|_|SttHttpError::InvalidRequest)?;
    if duration.is_zero() {
        return Err(SttHttpError::InvalidRequest);
    }
    runner.request(FixedRequest { method:VoiceMethod::Post,trust:&trust,url,key:"",uid:None,
        content_type:"application/x-www-form-urlencoded".into(),body:form(text,engine),timeout:duration },
        MAX_WAV_RESPONSE)
}

struct TtsHttpRunner;
impl TtsRunner for TtsHttpRunner {
    fn request(&mut self,req:FixedRequest<'_>,limit:usize)->Result<SttResponse,SttHttpError> {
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
}

/// Existing qwen-warm and Silero form synthesis, with no auth header.
pub fn post_warm_tts_http(url:&str,text:&str,engine:&str,timeout:f64,ca:Option<&[u8]>)->Result<SttResponse,SttHttpError> {
    post_with(url,text,engine,timeout,ca,&mut TtsHttpRunner)
}

fn site_with(base:&str,text:&str,engine:&str,uid:&str,timeout:f64,ca:Option<&[u8]>,runner:&mut impl TtsRunner)
    ->Result<SttResponse,SttHttpError> {
    let trust=voice_trust(base,ca)?;
    if base.contains('?') {
        return Err(SttHttpError::InvalidRoute);
    }
    let duration=Duration::try_from_secs_f64(timeout).map_err(|_|SttHttpError::InvalidRequest)?;
    if duration.is_zero() || uid.bytes().any(|byte|matches!(byte,0|b'\r'|b'\n')) {
        return Err(SttHttpError::InvalidRequest);
    }
    let base=base.trim_end_matches('/');
    let origin=url::Url::parse(base).map_err(|_|SttHttpError::InvalidRoute)?.origin();
    let speak=format!("{base}/api/speak");
    if !trust.accepts(&speak) {
        return Err(SttHttpError::InvalidRoute);
    }
    let first=runner.request(FixedRequest {
        method:VoiceMethod::Post,trust:&trust,url:&speak,key:"",uid:Some(uid),
        content_type:"application/x-www-form-urlencoded".into(),
        body:form(text,engine),timeout:duration,
    },MAX_SITE_JSON)?;
    if !(200..300).contains(&first.status) { return Ok(first); }
    let value:serde_json::Value=serde_json::from_slice(&first.body).map_err(|_|SttHttpError::InvalidAssetResponse)?;
    let suffix=value.get("audio_url").and_then(serde_json::Value::as_str)
        .ok_or(SttHttpError::InvalidAssetResponse)?;
    // The existing provider supplies a suffix to the configured base, never
    // another authority. Do not normalize traversal or encoded separators.
    let path=suffix.split('?').next().unwrap_or("").to_ascii_lowercase();
    if !suffix.starts_with('/') || suffix.starts_with("//")
        || path.contains("%2f") || path.contains("%5c") || path.contains("%00") {
        return Err(SttHttpError::InvalidAssetResponse);
    }
    let target=format!("{base}{suffix}");
    if !trust.accepts(&target)
        || url::Url::parse(&target).map_err(|_|SttHttpError::InvalidAssetResponse)?.origin()!=origin {
        return Err(SttHttpError::InvalidAssetResponse);
    }
    runner.request(FixedRequest {
        method:VoiceMethod::Get,trust:&trust,url:&target,key:"",uid:Some(uid),content_type:String::new(),
        body:Vec::new(),timeout:duration,
    },MAX_WAV_RESPONSE)
}

/// Existing qwen-site POST then same-origin asset GET with the same UID.
pub fn post_qwen_site_http(base:&str,text:&str,engine:&str,uid:&str,timeout:f64,ca:Option<&[u8]>)
    ->Result<SttResponse,SttHttpError> {
    site_with(base,text,engine,uid,timeout,ca,&mut TtsHttpRunner)
}

fn minimax_with(url:&str,key:&str,model:&str,voice:&str,text:&str,timeout:f64,
                ca:Option<&[u8]>,runner:&mut impl TtsRunner)->Result<SttResponse,SttHttpError> {
    let trust=voice_trust(url,ca)?;
    let duration=Duration::try_from_secs_f64(timeout).map_err(|_|SttHttpError::InvalidRequest)?;
    if duration.is_zero() || key.bytes().any(|byte|matches!(byte,0|b'\r'|b'\n')) {
        return Err(SttHttpError::InvalidRequest);
    }
    // Existing one-shot provider contract. The host still interprets the
    // provider's status/hex and runs the existing WAV/PCM quality chain.
    let payload=serde_json::json!({
        "model":model,"text":text,"stream":false,"language_boost":"Russian","output_format":"hex",
        "voice_setting":{"voice_id":voice,"speed":1.0,"vol":1.0,"pitch":0},
        "audio_setting":{"sample_rate":8000,"bitrate":128000,"format":"wav","channel":1}
    });
    let body=serde_json::to_vec(&payload).map_err(|_|SttHttpError::InvalidRequest)?;
    runner.request(FixedRequest {
        method:VoiceMethod::Post,trust:&trust,url,key,uid:None,
        content_type:"application/json".into(),body,timeout:duration,
    },MAX_MINIMAX_JSON)
}

/// Existing configured MiniMax one-shot synthesis, no model/account selection.
pub fn post_minimax_tts_http(url:&str,key:&str,model:&str,voice:&str,text:&str,timeout:f64,ca:Option<&[u8]>)
    ->Result<SttResponse,SttHttpError> {
    minimax_with(url,key,model,voice,text,timeout,ca,&mut TtsHttpRunner)
}

#[cfg(test)]
#[path = "voice_tts_http_tests.rs"]
mod tests;
