//! Pure header validation for a trusted connector's live history page.
//! Ports the pre-import checks in connector_live_history.refresh_history.
//! The caller owns evidence mode, account/peer/identity admission, per-message
//! validation, transport and passive import. A valid header never authorizes
//! freshness, a provider acknowledgement, import or any connector operation.
//! The v1 input/result payload remains internal until integration is reviewed.
use serde_json::{json, Value};

#[derive(Clone, Copy)]
enum Mode {
    Provider,
    Relay,
    Mirror,
}

const BASIC: [&str; 5] = [
    "messages",
    "next_cursor",
    "partial",
    "more_stored",
    "page_limit",
];
const RELAY: [&str; 1] = ["omitted_count"];
const MIRROR: [&str; 7] = [
    "exhausted",
    "projection_complete",
    "coverage",
    "native_boundary",
    "observed_at",
    "native_fetched",
    "provider_read_acknowledged",
];

fn exact_keys(value: &Value, required: &[&str], extra: &[&str]) -> bool {
    value.as_object().is_some_and(|object| {
        object.len() == required.len() + extra.len()
            && required
                .iter()
                .chain(extra)
                .all(|key| object.contains_key(*key))
    })
}

fn integer(value: &Value) -> bool {
    value.as_i64().is_some() || value.as_u64().is_some()
}

fn nullable_integer(value: &Value) -> bool {
    value.is_null() || integer(value)
}

fn mirror_evidence(page: &Value, partial: bool) -> bool {
    let (Some(exhausted), Some(complete), Some(coverage)) = (
        page["exhausted"].as_bool(),
        page["projection_complete"].as_bool(),
        page["coverage"].as_str(),
    ) else {
        return false;
    };
    let boundary = &page["native_boundary"];
    matches!(
        coverage,
        "accessible_provider_history" | "bounded_native_history_page"
    ) && page["observed_at"].as_f64().is_some_and(f64::is_finite)
        && page["provider_read_acknowledged"].as_bool() == Some(false)
        && exact_keys(
            boundary,
            &["before_id", "oldest_id", "fetched", "terminal_empty"],
            &[],
        )
        && integer(&boundary["before_id"])
        && boundary["terminal_empty"].as_bool() == Some(exhausted)
        && nullable_integer(&boundary["oldest_id"])
        && nullable_integer(&boundary["fetched"])
        && nullable_integer(&page["native_fetched"])
        && page["native_fetched"] == boundary["fetched"]
        && (!exhausted || (complete && !partial))
        && exhausted == (coverage == "accessible_provider_history")
}

fn valid_basic_header(count: u64, cursor_chars: u64, page_limit: u64, limit: u64) -> bool {
    count <= limit
        && cursor_chars <= 1024
        && page_limit > 0
        && page_limit <= limit
        && count <= page_limit
}

/// Ordinary selected live-history caller projects only typed lengths, counts
/// and booleans. This is the same header rule as the complete internal page
/// validator, without passing the cursor, rows, or provider authority.
pub(crate) fn evaluate_provider_shape(input: &Value) -> Result<Value, &'static str> {
    if !exact_keys(
        input,
        &[
            "limit",
            "message_count",
            "cursor_chars",
            "partial",
            "more_stored",
            "page_limit",
        ],
        &[],
    ) {
        return Err("invalid_request");
    }
    let limit = input["limit"]
        .as_u64()
        .filter(|n| *n > 0)
        .ok_or("invalid_request")?;
    let valid = match (
        input["message_count"].as_u64(),
        input["cursor_chars"].as_u64(),
        input["page_limit"].as_u64(),
    ) {
        (Some(count), Some(cursor_chars), Some(page_limit)) => {
            input["partial"].is_boolean()
                && input["more_stored"].is_boolean()
                && valid_basic_header(count, cursor_chars, page_limit, limit)
        }
        _ => false,
    };
    Ok(json!({"valid": valid}))
}

fn valid_header(page: &Value, limit: u64, mode: Mode) -> bool {
    let extra: &[&str] = match mode {
        Mode::Provider => &[],
        Mode::Relay => &RELAY,
        Mode::Mirror => &MIRROR,
    };
    if !exact_keys(page, &BASIC, extra) {
        return false;
    }
    let (Some(messages), Some(next_cursor), Some(partial), Some(page_limit)) = (
        page["messages"].as_array(),
        page["next_cursor"].as_str(),
        page["partial"].as_bool(),
        page["page_limit"].as_u64(),
    ) else {
        return false;
    };
    let count = messages.len() as u64;
    if !page["more_stored"].is_boolean()
        || !valid_basic_header(count, next_cursor.chars().count() as u64, page_limit, limit)
    {
        return false;
    }
    match mode {
        Mode::Provider => true,
        Mode::Relay => page["omitted_count"]
            .as_u64()
            .is_some_and(|omitted| omitted <= limit - count && (omitted == 0 || partial)),
        Mode::Mirror => mirror_evidence(page, partial),
    }
}

/// Exact ordinary provider header, not a relay/mirror or authority receipt.
pub(crate) fn valid_provider_page(page: &Value, limit: u64) -> bool {
    valid_header(page, limit, Mode::Provider)
}

/// Internal v1 payload evaluator, deliberately not registered in the public
/// command dispatcher. Mode is chosen by the trusted caller, not the page.
pub(crate) fn evaluate(input: &Value) -> Result<Value, &'static str> {
    if !exact_keys(input, &["mode", "limit", "page"], &[]) {
        return Err("invalid_request");
    }
    let mode = match input["mode"].as_str() {
        Some("provider") => Mode::Provider,
        Some("relay") => Mode::Relay,
        Some("mirror") => Mode::Mirror,
        _ => return Err("invalid_request"),
    };
    let limit = input["limit"]
        .as_u64()
        .filter(|n| *n > 0)
        .ok_or("invalid_request")?;
    Ok(json!({"valid":valid_header(&input["page"], limit, mode)}))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exact_existing_python_header_fixture() {
        let cases: Value =
            serde_json::from_str(include_str!("../tests/fixtures/live_history_header.json"))
                .unwrap();
        for case in cases.as_array().unwrap() {
            assert_eq!(
                evaluate(&case["input"]).unwrap(),
                json!({"valid":case["valid"]}),
                "{}",
                case["name"]
            );
        }
    }

    #[test]
    fn invalid_internal_payload_does_not_select_an_evidence_mode() {
        for input in [
            json!({}),
            json!({"mode":"other","limit":1,"page":{}}),
            json!({"mode":"relay","limit":true,"page":{}}),
            json!({"mode":"mirror","limit":0,"page":{}}),
            json!({"mode":"provider","limit":1,"page":{},"account_ref":"synthetic"}),
        ] {
            assert_eq!(evaluate(&input), Err("invalid_request"));
        }
        assert_eq!(
            evaluate(&json!({"mode":"provider","limit":1,"page":null})),
            Ok(json!({"valid":false}))
        );
    }
}
