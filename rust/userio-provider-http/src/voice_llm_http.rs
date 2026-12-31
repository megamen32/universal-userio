//! Fixed raw voice reply and Ollama warm effects, never an agent/tool request.
//! The existing host owns the selected provider route, auth and conversation.
use std::time::Duration;
use serde_json::{json,Value};
use crate::voice_stt_http::{voice_trust,read_voice_response,FixedRequest,SttHttpError,SttResponse,VoiceMethod};

const MAX_REPLY:usize=16*1024*1024;

trait LlmRunner {
    fn request(&mut self,req:FixedRequest<'_>)->Result<SttResponse,SttHttpError>;
}
struct DirectLlm;
impl LlmRunner for DirectLlm {
    fn request(&mut self,req:FixedRequest<'_>)->Result<SttResponse,SttHttpError> {
        read_voice_response(req,MAX_REPLY)
    }
}

fn reply_payload(mode:&str,model:&str,history:&[(String,String)],max_tokens:i64,effort:&str)
    ->Result<Value,SttHttpError> {
    // All actual existing raw voice history producers append only these
    // ordinary roles. No tool or fabricated provider-authority envelope.
    if history.iter().any(|(role,_)| !matches!(role.as_str(),"system"|"user"|"assistant")) {
        return Err(SttHttpError::InvalidRequest);
    }
    let messages:Vec<_>=history.iter().map(|(role,content)|json!({"role":role,"content":content})).collect();
    Ok(match mode {
        "ollama"=>json!({
            "model":model,"messages":messages,"stream":false,"think":false,"keep_alive":"30m",
            "options":{"temperature":0.2,"num_predict":100}
        }),
        "openai-compatible"=>json!({
            "model":model,"messages":messages,"stream":false,"temperature":0.2,
            "max_completion_tokens":max_tokens,"reasoning_effort":effort
        }),
        "glm-fallback" if matches!(effort,"low"|"high"|"max")=>json!({
            "model":model,"messages":messages,"stream":false,"temperature":1,
            "max_tokens":max_tokens,"reasoning_effort":effort
        }),
        _=>return Err(SttHttpError::InvalidRequest),
    })
}

fn post_with(url:&str,key:&str,payload:Value,timeout:f64,ca:Option<&[u8]>,runner:&mut impl LlmRunner)
    ->Result<SttResponse,SttHttpError> {
    let trust=voice_trust(url,ca)?;
    let duration=Duration::try_from_secs_f64(timeout).map_err(|_|SttHttpError::InvalidRequest)?;
    if duration.is_zero() || key.bytes().any(|b|matches!(b,0|b'\r'|b'\n')) {
        return Err(SttHttpError::InvalidRequest);
    }
    let body=serde_json::to_vec(&payload).map_err(|_|SttHttpError::InvalidRequest)?;
    runner.request(FixedRequest {
        method:VoiceMethod::Post,trust:&trust,url,key,uid:None,
        content_type:"application/json".into(),body,timeout:duration,
    })
}

fn reply_with(url:&str,key:&str,mode:&str,model:&str,history:&[(String,String)],max_tokens:i64,
              effort:&str,timeout:f64,ca:Option<&[u8]>,runner:&mut impl LlmRunner)
    ->Result<SttResponse,SttHttpError> {
    post_with(url,key,reply_payload(mode,model,history,max_tokens,effort)?,timeout,ca,runner)
}

fn warm_with(url:&str,model:&str,timeout:f64,ca:Option<&[u8]>,runner:&mut impl LlmRunner)
    ->Result<SttResponse,SttHttpError> {
    post_with(url,"",json!({"model":model,"prompt":"","stream":false,"keep_alive":"30m"}),timeout,ca,runner)
}

/// Actual host-selected one-shot generation, no routing or retry here.
pub fn post_voice_reply_http(url:&str,key:&str,mode:&str,model:&str,history:&[(String,String)],max_tokens:i64,
                             effort:&str,timeout:f64,ca:Option<&[u8]>)->Result<SttResponse,SttHttpError> {
    reply_with(url,key,mode,model,history,max_tokens,effort,timeout,ca,&mut DirectLlm)
}

/// Actual host startup Ollama warm call, with the original no-bearer payload.
pub fn post_voice_warm_http(url:&str,model:&str,timeout:f64,ca:Option<&[u8]>)->Result<SttResponse,SttHttpError> {
    warm_with(url,model,timeout,ca,&mut DirectLlm)
}

#[cfg(test)]
#[path = "voice_llm_http_tests.rs"]
mod tests;
