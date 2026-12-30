//! Pure interpretation of connector answers under contract v1.
//! Anything that is not a clear answer to the exact request is unknown.

use serde_json::Value;

/// What the transport saw.
#[derive(Debug, Clone, PartialEq)]
pub enum Wire {
    /// A JSON body came back.
    Answer(Value),
    /// The request certainly never left (no token, connection refused).
    NotSent,
    /// Sent or maybe sent, but no usable answer (timeout, broken body).
    Lost,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Outcome {
    Done(Value),
    Refused(String),
    Unknown,
}

const REFUSALS: &[&str] = &["invalid_request", "forbidden", "unsupported_operation", "not_found"];
const READ_ERRORS: &[&str] =
    &["invalid_request", "forbidden", "unsupported_operation", "not_found", "unavailable"];

/// The answer body when it belongs to `rid`.
fn mine<'a>(wire: &'a Wire, rid: &str) -> Option<&'a Value> {
    match wire {
        Wire::Answer(v) if v["version"] == 1 && v["request_id"] == rid => Some(v),
        _ => None,
    }
}

fn error_code(v: &Value) -> Option<&str> {
    (v["ok"] == false).then(|| v["error"]["code"].as_str()).flatten()
}

pub fn read(wire: &Wire, rid: &str) -> Outcome {
    if *wire == Wire::NotSent {
        return Outcome::Refused("unavailable".into());
    }
    match mine(wire, rid) {
        Some(v) if v["ok"] == true && v.get("result").is_some() => Outcome::Done(v["result"].clone()),
        Some(v) => match error_code(v) {
            Some(c) if READ_ERRORS.contains(&c) => Outcome::Refused(c.into()),
            _ => Outcome::Unknown,
        },
        None => Outcome::Unknown,
    }
}

fn text(v: &Value, key: &str) -> Option<String> {
    v[key].as_str().filter(|s| !s.is_empty()).map(str::to_string)
}

/// A send is done only with `status:sent`, the same recipient and a message
/// reference; it is refused only by an explicit pre-submission refusal.
pub fn send(wire: &Wire, rid: &str, peer: &str) -> Outcome {
    if *wire == Wire::NotSent {
        return Outcome::Refused("unavailable".into());
    }
    let Some(v) = mine(wire, rid) else { return Outcome::Unknown };
    let r = &v["result"];
    if v["ok"] == true && r["status"] == "sent" && (peer.is_empty() || r["peer_ref"] == peer) && text(r, "message_ref").is_some() {
        return Outcome::Done(r.clone());
    }
    match error_code(v) {
        Some(c) if REFUSALS.contains(&c) && v["error"]["effect"] == "none" => Outcome::Refused(c.into()),
        _ => Outcome::Unknown,
    }
}

/// Readback of an earlier send: `sent` (with reference), `absent` or `unknown`.
pub fn readback(wire: &Wire, rid: &str, peer: &str) -> Option<Value> {
    let v = mine(wire, rid)?;
    let r = &v["result"];
    let fits = v["ok"] == true && r["peer_ref"] == peer;
    match r["status"].as_str() {
        Some("sent") if fits && text(r, "message_ref").is_some() => Some(r.clone()),
        Some("absent") | Some("unknown") if fits => Some(r.clone()),
        _ => None,
    }
}

/// Capability list from a discovery body.
pub fn capabilities(body: &Value) -> Option<Vec<String>> {
    if body["version"] != 1 {
        return None;
    }
    body["capabilities"]
        .as_array()?
        .iter()
        .map(|c| c.as_str().map(str::to_string))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn sends() {
        let ok = Wire::Answer(json!({"version":1,"request_id":"r","ok":true,
            "result":{"status":"sent","peer_ref":"p","message_ref":"9"}}));
        assert!(matches!(send(&ok, "r", "p"), Outcome::Done(_)));
        assert_eq!(send(&ok, "other", "p"), Outcome::Unknown);
        assert_eq!(send(&ok, "r", "q"), Outcome::Unknown);
        let no = Wire::Answer(json!({"version":1,"request_id":"r","ok":false,
            "error":{"code":"forbidden","effect":"none"}}));
        assert_eq!(send(&no, "r", "p"), Outcome::Refused("forbidden".into()));
        let vague = Wire::Answer(json!({"version":1,"request_id":"r","ok":false,"error":{"code":"forbidden"}}));
        assert_eq!(send(&vague, "r", "p"), Outcome::Unknown);
        assert_eq!(send(&Wire::Lost, "r", "p"), Outcome::Unknown);
        assert_eq!(capabilities(&json!({"version":1,"capabilities":["a"]})), Some(vec!["a".into()]));
        assert_eq!(capabilities(&json!({"version":2,"capabilities":["a"]})), None);
    }
}
