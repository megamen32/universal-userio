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

#[cfg(test)]
#[path = "voice_control_dispatch_tests.rs"]
mod tests;
