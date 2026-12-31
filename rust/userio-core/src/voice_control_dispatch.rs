//! Typed dispatch of a line already read by the admitted private host control
//! callback. This is not a listener, caller identity or any account grant.
use serde_json::Value;

const MAX_LINE:usize=64*1024; // existing asyncio StreamReader default (newline excluded)

#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub enum ControlRoute {
    Question,
    MatrixTransport,
    MatrixAnswerTransport,
    TelegramTransport,
    PrepareIncoming,
    Prepare,
}
impl ControlRoute {
    pub fn as_str(self)->&'static str {
        match self {
            Self::Question=>"question",
            Self::MatrixTransport=>"matrix_transport",
            Self::MatrixAnswerTransport=>"matrix_answer_transport",
            Self::TelegramTransport=>"telegram_transport",
            Self::PrepareIncoming=>"prepare_incoming",
            Self::Prepare=>"prepare",
        }
    }
}

#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub enum ControlError { InvalidFraming, InvalidJson, InvalidAction }

/// Preserve the actual legacy dispatch including actionless ordinary prepare
/// and its existing default branch. The downstream caller still validates
/// every account/session/context and owns all transport/prepare effects.
pub fn decode_control_request(line:&[u8])->Result<(ControlRoute,Value),ControlError> {
    let payload=line.strip_suffix(b"\n").unwrap_or(line);
    if payload.len()>MAX_LINE || payload.contains(&b'\n') {
        return Err(ControlError::InvalidFraming);
    }
    let text=std::str::from_utf8(payload).map_err(|_|ControlError::InvalidJson)?;
    let value:Value=serde_json::from_str(text).map_err(|_|ControlError::InvalidJson)?;
    let request=value.as_object().ok_or(ControlError::InvalidJson)?;
    let route=match request.get("action") {
        Some(Value::String(action))=>match action.as_str() {
            "question_call"|"question_call_probe"=>ControlRoute::Question,
            "matrix_transport"=>ControlRoute::MatrixTransport,
            "matrix_answer_transport"=>ControlRoute::MatrixAnswerTransport,
            "telegram_transport"=>ControlRoute::TelegramTransport,
            "prepare_incoming"=>ControlRoute::PrepareIncoming,
            _=>ControlRoute::Prepare,
        },
        // Legacy's first membership-in-set check rejects unhashable action.
        Some(Value::Array(_)|Value::Object(_))=>return Err(ControlError::InvalidAction),
        _=>ControlRoute::Prepare,
    };
    Ok((route,value))
}

/// Existing private worker pipe frames: caller keeps the original bytes and
/// actual process/writer, and the admitted worker owns all account authority.
pub fn validate_voice_transport_frame(mode: &str, line: &[u8]) -> Result<(), &'static str> {
    parse_voice_transport_frame(mode,line).map(|_|())
}

fn parse_voice_transport_frame(mode: &str, line: &[u8]) -> Result<Value, &'static str> {
    let capacity = match mode {
        "matrix_control" => "Matrix control exceeds limit",
        "matrix_event" => "Matrix transport event exceeds limit",
        "telegram_control" => "Telegram input exceeds limit",
        "telegram_event" => "Telegram event exceeds limit",
        _ => return Err("unknown voice transport frame"),
    };
    if line.is_empty() || line.len() > MAX_LINE {
        return Err(capacity);
    }
    let value: Value = serde_json::from_slice(line).map_err(|_| "invalid voice transport JSON")?;
    let kind = value.get("type").and_then(Value::as_str);
    match mode {
        "matrix_control" if kind != Some("matrix_crypto_result") => {
            Err("unsupported Matrix control frame")
        }
        "telegram_control"
            if !matches!(kind, Some("rpc_result" | "telegram_update" | "hangup")) =>
        {
            Err("unsupported Telegram control frame")
        }
        _ => Ok(value),
    }
}

fn json_truthy(value:&Value)->bool{
    match value{
        Value::Null=>false,
        Value::Bool(v)=>*v,
        Value::Number(v)=>v.as_f64().is_some_and(|x|x!=0.0),
        Value::String(v)=>!v.is_empty(),
        Value::Array(v)=>!v.is_empty(),
        Value::Object(v)=>!v.is_empty(),
    }
}

/// Correlate the single private Matrix media RPC before the existing
/// caller/device membership and encryption key installer sees the result.
/// Never log or synthesize the response/key material.
pub fn decode_matrix_crypto_response(line:&[u8],expected:&str)->Result<Value,&'static str>{
    if line.is_empty() || line.len()>MAX_LINE{return Err("Matrix crypto control disconnected");}
    let mut response=parse_voice_transport_frame("matrix_control",line)
        .map_err(|_|"Matrix crypto control failed")?;
    if response.get("request_id").and_then(Value::as_str)!=Some(expected)
        || response.get("error").is_some_and(json_truthy){
        return Err("Matrix crypto control failed");
    }
    response.as_object_mut().and_then(|object|object.remove("result"))
        .ok_or("Matrix crypto control failed")
}

#[cfg(test)]
#[path = "voice_control_dispatch_tests.rs"]
mod tests;
