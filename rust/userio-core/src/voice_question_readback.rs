//! Actual durable question result projection. The existing row identity and
//! intent digest are supplied by the owning Python ledger; no writes or calls.
use crate::voice_question_receipt::question_terminal_event;
use serde_json::{json, Value};

fn valid_terminal(facts: &Value, state: &str, receipt: &Value) -> bool {
    let Some(event) = question_terminal_event(state) else {
        return false;
    };
    let mut expected = json!({"protocol":"noticeplace.question.v1","event":event,
        "callId":facts["call_id"],"call_id":facts["call_id"],"request_id":facts["request_id"],
        "attempt_id":facts["attempt_id"],"actor":facts["actor"],"state":state});
    if state == "confirmed" {
        let (Some(value), Some(method)) = (receipt["value"].as_str(), receipt["method"].as_str())
        else {
            return false;
        };
        if !matches!(method, "dtmf" | "speech")
            || !facts["choices"].as_array().is_some_and(|choices| {
                choices
                    .iter()
                    .any(|choice| choice[0].as_str() == Some(value))
            })
        {
            return false;
        }
        expected["value"] = json!(value);
        expected["method"] = json!(method);
        expected["input_method"] = json!(method);
        expected["readback"] = json!(true);
        expected["confirmed"] = json!(true);
        expected["confirmation"] = json!(true);
    }
    receipt == &expected
}

pub fn voice_question_readback(raw: &str) -> Result<String, &'static str> {
    let facts: Value = serde_json::from_str(raw).map_err(|_| "invalid question readback facts")?;
    let (Some(mut state), Some(mut reason), Some(owned), Some(valid)) = (
        facts["status"].as_str(),
        facts["reason"].as_str(),
        facts["owned"].as_bool(),
        facts["intent_valid"].as_bool(),
    ) else {
        return Err("invalid question readback facts");
    };
    if ["request_id", "attempt_id", "call_id", "actor"]
        .iter()
        .any(|key| !facts[*key].is_string())
        || !facts["not_after"].is_number()
    {
        return Err("invalid question readback identity");
    }
    let mut receipt = None;
    if !valid {
        state = "unknown";
        reason = "question_intent_mismatch";
    } else if question_terminal_event(state).is_some() {
        let candidate = facts["receipt"]
            .as_str()
            .and_then(|raw| serde_json::from_str::<Value>(raw).ok());
        if let Some(value) = candidate.filter(|value| valid_terminal(&facts, state, value)) {
            receipt = Some(value);
        } else {
            state = "unknown";
            reason = "terminal_receipt_invalid";
        }
    } else if !matches!(state, "admitted" | "dialling" | "in_call") {
        state = "unknown";
        reason = "question_state_invalid";
    } else if facts["receipt"].as_str().is_some_and(|raw| !raw.is_empty()) {
        state = "unknown";
        reason = "terminal_receipt_invalid";
    } else if matches!(state, "dialling" | "in_call") && !owned {
        state = "unknown";
    }
    let mut view = json!({"protocol":"noticeplace.question.v1","attempt_id":facts["attempt_id"],
        "request_id":facts["request_id"],"call_id":facts["call_id"],"state":state,
        "status":if state=="not_dialled" {"never_admitted"} else {"sent"},"not_after":facts["not_after"]});
    if !reason.is_empty() {
        view["reason"] = json!(reason);
    }
    if let Some(receipt) = receipt {
        view["receipt"] = receipt;
    }
    Ok(view.to_string())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_terminal_proof_or_unknown() {
        let receipt = json!({"protocol":"noticeplace.question.v1","event":"question_answer","callId":"c","call_id":"c",
            "request_id":"r","attempt_id":"a","actor":"owner","state":"confirmed","value":"no","method":"speech",
            "input_method":"speech","readback":true,"confirmed":true,"confirmation":true});
        let mut facts = json!({"request_id":"r","attempt_id":"a","call_id":"c","actor":"owner","status":"confirmed",
            "reason":"","not_after":20.,"owned":false,"intent_valid":true,"choices":[["no","нет"]],"receipt":receipt.to_string()});
        let view: Value =
            serde_json::from_str(&voice_question_readback(&facts.to_string()).unwrap()).unwrap();
        assert_eq!(view["state"], "confirmed");
        assert_eq!(view["receipt"], receipt);
        facts["receipt"] = Value::Null;
        let view: Value =
            serde_json::from_str(&voice_question_readback(&facts.to_string()).unwrap()).unwrap();
        assert_eq!(view["state"], "unknown");
        assert!(view.get("receipt").is_none());
    }
}
