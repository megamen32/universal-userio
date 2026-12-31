//! Fixed direct warm TTS POST selected by the existing voice provider.
//! The existing host owns endpoint/engine/text/timeout and WAV validation.
use std::{io::Read,time::Duration};
use crate::voice_stt_http::{direct_http,failure,send_direct,FixedRequest,SttHttpError,SttResponse};

const MAX_WAV_RESPONSE:usize=64*1024*1024+64*1024;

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

trait WarmRunner {
    fn post(&mut self,req:FixedRequest<'_>)->Result<SttResponse,SttHttpError>;
}

fn post_with(url:&str,text:&str,engine:&str,timeout:f64,runner:&mut impl WarmRunner)
    ->Result<SttResponse,SttHttpError> {
    if !direct_http(url) {
        return Err(SttHttpError::InvalidRoute);
    }
    let duration=Duration::try_from_secs_f64(timeout).map_err(|_|SttHttpError::InvalidRequest)?;
    if duration.is_zero() {
        return Err(SttHttpError::InvalidRequest);
    }
    // Python quote_plus leaves ~ unescaped and escapes *, unlike WHATWG form
    // serializers. Preserve the existing UTF-8 bytes and field order exactly.
    let body=format!("text={}&language=Russian&engine={}",quote_plus(text),quote_plus(engine)).into_bytes();
    runner.post(FixedRequest { url,key:"",content_type:"application/x-www-form-urlencoded".into(),
        body,timeout:duration })
}

struct WarmHttpRunner;
impl WarmRunner for WarmHttpRunner {
    fn post(&mut self,req:FixedRequest<'_>)->Result<SttResponse,SttHttpError> {
        let response=match send_direct(req)? {
            Ok(response)=>response,
            Err(status)=>return Ok(SttResponse { status,body:vec![] }),
        };
        let status=response.status();
        if !(200..300).contains(&status) {
            return Ok(SttResponse { status,body:vec![] });
        }
        let mut body=Vec::new();
        response.into_reader().take(MAX_WAV_RESPONSE as u64+1).read_to_end(&mut body)
            .map_err(|error|failure(&error))?;
        if body.len()>MAX_WAV_RESPONSE { return Err(SttHttpError::ResponseLimit); }
        Ok(SttResponse { status,body })
    }
}

/// Existing qwen-warm configured synthesis only, with no auth header.
pub fn post_qwen_warm_http(url:&str,text:&str,engine:&str,timeout:f64)->Result<SttResponse,SttHttpError> {
    post_with(url,text,engine,timeout,&mut WarmHttpRunner)
}

#[cfg(test)]
#[path = "voice_tts_http_tests.rs"]
mod tests;
