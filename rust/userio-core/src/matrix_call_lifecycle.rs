//! State transition for an already admitted Matrix worker connection.
//! The caller owns its authenticated route, UUID binding, IO and receipt.
use serde_json::{json, Value};

pub(crate) fn evaluate(input: &Value) -> Result<Value, &'static str> {
    if !crate::command::keys(
        input,
        &[
            "status",
            "answered",
            "kind",
            "bound",
            "routed",
            "received",
            "max_pcm_bytes",
        ],
    ) {
        return Err("invalid_request");
    }
    let (Some(status), Some(answered), Some(kind), Some(bound), Some(routed), Some(max_pcm)) = (
        input["status"].as_str(),
        input["answered"].as_bool(),
        input["kind"].as_str(),
        input["bound"].as_bool(),
        input["routed"].as_bool(),
        input["max_pcm_bytes"].as_u64(),
    ) else {
        return Err("invalid_request");
    };
    if !matches!(
        status,
        "accepted" | "ringing" | "active" | "completed" | "unanswered" | "unknown" | "failed"
    ) {
        return Err("invalid_request");
    }
    let active = matches!(status, "accepted" | "ringing" | "active");
    let terminal = matches!(status, "completed" | "unanswered");
    let plan = |action: &str, state: &str, answer: bool, pcm: Option<u64>| json!({"action":action,"status":state,"answered":answer,"received_audio_bytes":pcm});
    let ignore = || plan("ignore", status, answered, None);
    match kind {
        "disconnect" => Ok(plan(
            "apply",
            if active { "unknown" } else { status },
            answered,
            None,
        )),
        "ended" if bound && !terminal => {
            let pcm = input["received"]
                .as_u64()
                .filter(|n| routed && *n <= max_pcm && *n % 2 == 0);
            Ok(plan(
                "apply",
                if answered { "completed" } else { "unanswered" },
                answered,
                pcm,
            ))
        }
        "ended" => Ok(ignore()),
        "ringing" | "active" if bound && active && !(status == "active" && kind == "ringing") => {
            Ok(plan("apply", kind, answered || kind == "active", None))
        }
        "ringing" | "active" => Ok(ignore()),
        _ => Err("invalid_request"),
    }
}
