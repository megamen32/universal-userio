//! Pure lifecycle for one already admitted Telegram worker connection.
use serde_json::{json, Value};

pub(crate) fn dial(input: &Value) -> Result<Value, &'static str> {
    if !crate::command::keys(input, &["attempted", "stopping", "terminal"]) {
        return Err("invalid_request");
    }
    let (Some(attempted), Some(stopping), Some(terminal)) = (
        input["attempted"].as_bool(),
        input["stopping"].as_bool(),
        input["terminal"].as_bool(),
    ) else {
        return Err("invalid_request");
    };
    Ok(
        json!({"action":if attempted {"duplicate"} else if stopping || terminal {"refuse"} else {"allow"}}),
    )
}

pub(crate) fn lifecycle(input: &Value) -> Result<Value, &'static str> {
    if !crate::command::keys(input, &["status", "answered", "kind", "rpc_attempted"]) {
        return Err("invalid_request");
    }
    let (Some(status), Some(answered), Some(kind), Some(attempted)) = (
        input["status"].as_str(),
        input["answered"].as_bool(),
        input["kind"].as_str(),
        input["rpc_attempted"].as_bool(),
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
    let plan = |action: &str, state: &str, answer: bool| json!({"action":action,"status":state,"answered":answer});
    let ignore = || plan("ignore", status, answered);
    match kind {
        "disconnect" => Ok(plan(
            "apply",
            if active {
                if attempted {
                    "unknown"
                } else {
                    "failed"
                }
            } else {
                status
            },
            answered,
        )),
        "ended" if !matches!(status, "completed" | "unanswered" | "unknown") => Ok(plan(
            "apply",
            if answered { "completed" } else { "unanswered" },
            answered,
        )),
        "ended" => Ok(ignore()),
        "prepared" if active && status != "active" => Ok(plan("apply", "ringing", answered)),
        "connected" | "active" if active => Ok(plan("apply", "active", true)),
        "prepared" | "connected" | "active" => Ok(ignore()),
        _ => Err("invalid_request"),
    }
}
