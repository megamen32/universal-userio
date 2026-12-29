//! Pure validation of native scheduling requests. The caller supplies typed
//! lexemes and elapsed UTC seconds; this module never reads a clock or account.
use crate::command::keys;
use serde_json::{json, Value};

const MIN_SECONDS: i64 = 60;
const MAX_SECONDS: i64 = 366 * 86_400;

pub(crate) fn evaluate(input: &Value) -> Option<Value> {
    let op = input["operation"].as_str()?;
    let error = match input["phase"].as_str()? {
        "before_lookup" => {
            if !keys(input, &["phase", "operation", "confirmed", "date_present", "delta_seconds"]) {
                return None;
            }
            let confirmed = input["confirmed"].as_bool()?;
            let date_present = input["date_present"].as_bool()?;
            let delta = &input["delta_seconds"];
            if !delta.is_null() && delta.as_i64().is_none() {
                return None;
            }
            if op != "scheduled_list" && !confirmed {
                Some("exact_confirmation_required")
            } else if (date_present || op == "schedule")
                && !delta.as_i64().is_some_and(|n| (MIN_SECONDS..MAX_SECONDS).contains(&n))
            {
                Some("invalid_schedule_date")
            } else if !matches!(op, "schedule" | "scheduled_list" | "scheduled_edit" | "scheduled_cancel") {
                Some("unknown_tool")
            } else {
                None
            }
        }
        "after_account" => {
            if !keys(input, &["phase", "operation", "message_id_integer", "version_truthy", "date_present", "text_is_string"])
                || !matches!(op, "scheduled_list" | "scheduled_edit" | "scheduled_cancel")
            {
                return None;
            }
            let message_id_integer = input["message_id_integer"].as_bool()?;
            let version_truthy = input["version_truthy"].as_bool()?;
            let date_present = input["date_present"].as_bool()?;
            let text_is_string = input["text_is_string"].as_bool()?;
            if op != "scheduled_list" && (!message_id_integer || !version_truthy) {
                Some("scheduled_version_required")
            } else if op == "scheduled_edit" && !date_present && !text_is_string {
                Some("scheduled_change_required")
            } else {
                None
            }
        }
        _ => return None,
    };
    Some(json!({"error":error}))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn initial_epoch_window_and_order() {
        for (op, confirm, present, delta, expected) in [
            ("schedule", false, true, None, Some("exact_confirmation_required")),
            ("schedule", true, false, None, Some("invalid_schedule_date")),
            ("schedule", true, true, Some(59), Some("invalid_schedule_date")),
            ("schedule", true, true, Some(60), None),
            ("schedule", true, true, Some(MAX_SECONDS - 1), None),
            ("schedule", true, true, Some(MAX_SECONDS), Some("invalid_schedule_date")),
            ("scheduled_list", false, false, None, None),
            ("scheduled_list", false, true, None, Some("invalid_schedule_date")),
            ("unknown", true, true, None, Some("invalid_schedule_date")),
            ("unknown", true, false, None, Some("unknown_tool")),
        ] {
            let input = json!({"phase":"before_lookup","operation":op,"confirmed":confirm,
                "date_present":present,"delta_seconds":delta});
            assert_eq!(evaluate(&input), Some(json!({"error":expected})));
        }
    }

    #[test]
    fn post_account_shape_and_order() {
        for (op, id, version, date, text, expected) in [
            ("scheduled_list", false, false, false, false, None),
            ("scheduled_edit", false, true, false, false, Some("scheduled_version_required")),
            ("scheduled_edit", true, false, false, false, Some("scheduled_version_required")),
            ("scheduled_edit", true, true, false, false, Some("scheduled_change_required")),
            ("scheduled_edit", true, true, false, true, None),
            ("scheduled_edit", true, true, true, false, None),
            ("scheduled_cancel", true, true, false, false, None),
        ] {
            let input = json!({"phase":"after_account","operation":op,"message_id_integer":id,
                "version_truthy":version,"date_present":date,"text_is_string":text});
            assert_eq!(evaluate(&input), Some(json!({"error":expected})));
        }
    }
}
