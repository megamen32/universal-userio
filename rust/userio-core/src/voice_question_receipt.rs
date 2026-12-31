//! Terminal question result from the caller's already admitted intent.
//! No durable claim, transport or call authority.
use serde_json::json;

pub type QuestionTalkEvidence = (
    String,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
);

pub(crate) fn question_terminal_event(state: &str) -> Option<&'static str> {
    match state {
        "confirmed" => Some("question_answer"),
        "no_answer" => Some("no_answer"),
        "refused" | "not_dialled" => Some("ended"),
        "unknown" => Some("error"),
        _ => None,
    }
}
pub fn voice_question_receipt(
    request: &str,
    attempt: &str,
    call_id: &str,
    actor: &str,
    state: &str,
    choices: Vec<(String, String)>,
    talk: Option<QuestionTalkEvidence>,
) -> Result<String, &'static str> {
    let event = question_terminal_event(state).ok_or("invalid terminal question state")?;
    let mut result = json!({"protocol":"noticeplace.question.v1","event":event,"callId":call_id,
        "call_id":call_id,"request_id":request,"attempt_id":attempt,"actor":actor,"state":state});
    if state == "confirmed" {
        let Some((phase, Some(outcome), Some(value), Some(label), Some(method))) = talk else {
            return Err("unconfirmed question receipt");
        };
        if phase != "done"
            || outcome != "confirmed"
            || !matches!(method.as_str(), "dtmf" | "speech")
            || !choices
                .iter()
                .any(|choice| choice.0 == value && choice.1 == label)
        {
            return Err("unconfirmed question receipt");
        }
        result["value"] = json!(value);
        result["method"] = json!(method);
        result["input_method"] = json!(method);
        result["readback"] = json!(true);
        result["confirmed"] = json!(true);
        result["confirmation"] = json!(true);
    }
    Ok(result.to_string())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_terminal_receipt_and_confirmed_choice() {
        let choices = vec![("yes".into(), "да".into()), ("no".into(), "нет".into())];
        let good = (
            "done".into(),
            Some("confirmed".into()),
            Some("no".into()),
            Some("нет".into()),
            Some("dtmf".into()),
        );
        let raw = voice_question_receipt(
            "r",
            "a",
            "c",
            "owner",
            "confirmed",
            choices.clone(),
            Some(good.clone()),
        )
        .unwrap();
        let value: serde_json::Value = serde_json::from_str(&raw).unwrap();
        assert_eq!(value["value"], "no");
        assert_eq!(value["callId"], "c");
        let mut bad = good.clone();
        bad.0 = "confirm".into();
        assert!(voice_question_receipt(
            "r",
            "a",
            "c",
            "owner",
            "confirmed",
            choices.clone(),
            Some(bad)
        )
        .is_err());
        let raw =
            voice_question_receipt("r", "a", "c", "owner", "unknown", choices, Some(good)).unwrap();
        let value: serde_json::Value = serde_json::from_str(&raw).unwrap();
        assert_eq!(value["event"], "error");
        assert!(value.get("value").is_none());
    }
}
