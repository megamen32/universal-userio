//! Internal pure provider history identity reconciliation, after the trusted
//! caller has validated the page header and obtained scoped store/project
//! evidence. Port of the corresponding checks in connector_live_history.
//! No route, store lookup, receipt, provider read acknowledgement, import,
//! or authorization. In particular valid identities do NOT permit writes.
use serde_json::{json, Value};

#[derive(Clone, Copy)]
enum Mode {
    Provider,
    Relay,
    Mirror,
}

const SCOPE_KEYS: [&str; 5] = [
    "owner_id",
    "account_ref",
    "conversation_id",
    "peer_id",
    "channel",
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

fn bounded_nonempty(value: &Value, max: usize) -> Option<&str> {
    value
        .as_str()
        .filter(|s| !s.is_empty() && s.chars().count() <= max)
}

fn optional_string(object: &Value, key: &str) -> bool {
    object.get(key).is_none_or(Value::is_string)
}

struct ValidatedIdentity<'a> {
    message_id: &'a str,
    provider_message_id: &'a str,
    existing: bool,
}

fn validate_item<'a>(
    scope: &Value,
    mode: Mode,
    item: &'a Value,
    evidence: &Value,
) -> Result<ValidatedIdentity<'a>, &'static str> {
    let invalid = "invalid_provider_history";
    let source = &item["source"];
    let author = &item["author"];
    if !item.is_object() || !source.is_object() || !author.is_object() {
        return Err(invalid);
    }
    // The provider item cannot choose a scope, including peer or account.
    if !SCOPE_KEYS[1..]
        .iter()
        .all(|key| source[*key] == scope[*key])
    {
        return Err(invalid);
    }
    let message_id = bounded_nonempty(&source["message_id"], 512).ok_or(invalid)?;
    let provider_message_id =
        bounded_nonempty(&source["provider_message_id"], 256).ok_or(invalid)?;
    if bounded_nonempty(&author["id"], 512).is_none()
        || !item["text"]
            .as_str()
            .is_some_and(|s| s.chars().count() <= 1_000_000)
        || !item["media"]
            .as_array()
            .is_some_and(|media| media.len() <= 100)
        || !matches!(
            source["direction"].as_str(),
            Some("incoming" | "outgoing" | "system")
        )
        || !optional_string(source, "reply_to_provider_message_id")
        || !optional_string(source, "thread_id")
        || !item["at"]
            .as_f64()
            .is_some_and(|at| at.is_finite() && at > 0.0)
    {
        return Err(invalid);
    }

    // Only the trusted caller may construct this evidence from the exact
    // scoped lookup/project; a missing field is unknown, not "no stored row".
    if !exact_keys(
        evidence,
        &SCOPE_KEYS,
        &[
            "message_id",
            "existing_conversation_id",
            "normalized_provider_message_id",
        ],
    ) || !SCOPE_KEYS.iter().all(|key| evidence[*key] == scope[*key])
        || evidence["message_id"].as_str() != Some(message_id)
        || evidence["normalized_provider_message_id"].as_str() != Some(provider_message_id)
    {
        return Err(invalid);
    }
    let existing = match &evidence["existing_conversation_id"] {
        Value::Null => false,
        value if value.as_str() == scope["conversation_id"].as_str() => true,
        _ => return Err(invalid),
    };
    if matches!(mode, Mode::Mirror) && !existing {
        return Err(invalid);
    }

    Ok(ValidatedIdentity {
        message_id,
        provider_message_id,
        existing,
    })
}

/// This payload remains private until a live store/admission adapter is
/// independently reviewed. It is not registered in the v1 dispatcher.
pub(crate) fn evaluate(input: &Value) -> Result<Value, &'static str> {
    if !exact_keys(input, &["scope", "mode", "items", "evidence"], &[]) {
        return Err("invalid_request");
    }
    let scope = &input["scope"];
    if !exact_keys(scope, &SCOPE_KEYS, &[])
        || !SCOPE_KEYS
            .iter()
            .all(|key| scope[*key].as_str().is_some_and(|s| !s.is_empty()))
    {
        return Err("invalid_request");
    }
    let mode = match input["mode"].as_str() {
        Some("provider") => Mode::Provider,
        Some("relay") => Mode::Relay,
        Some("mirror") => Mode::Mirror,
        _ => return Err("invalid_request"),
    };
    let items = input["items"].as_array().ok_or("invalid_request")?;
    let evidence = input["evidence"].as_array().ok_or("invalid_request")?;
    if items.len() != evidence.len() {
        return Err("invalid_provider_history");
    }

    // Match the existing all-page duplicate check before any item plan.
    let pairs = Value::Array(
        items
            .iter()
            .map(|item| {
                json!([
                    item["source"]["message_id"],
                    item["source"]["provider_message_id"]
                ])
            })
            .collect(),
    );
    if !crate::read_contract::unique_live_history_ids(&pairs) {
        return Err("invalid_provider_history");
    }
    let plan: Vec<_> = items
        .iter()
        .zip(evidence)
        .map(|(item, row)| validate_item(scope, mode, item, row))
        .collect::<Result<_, _>>()?;

    // Return only the complete ordered identity plan, not actual media/text,
    // a freshness claim, import directive, receipt, or a partial result.
    Ok(json!({"identities":plan.iter().map(|identity| json!({
        "message_id":identity.message_id,
        "provider_message_id":identity.provider_message_id,
        "existing":identity.existing,
    })).collect::<Vec<_>>()}))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cases() -> Value {
        serde_json::from_str(include_str!("../tests/fixtures/live_history_plan.json")).unwrap()
    }

    #[test]
    fn exact_existing_python_item_fixture() {
        for case in cases().as_array().unwrap() {
            let input = &case["input"];
            let result = evaluate(input);
            if case["valid"] == true {
                let expected = input["items"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .zip(input["evidence"].as_array().unwrap())
                    .map(|(item, evidence)| {
                        json!({
                            "message_id":item["source"]["message_id"],
                            "provider_message_id":item["source"]["provider_message_id"],
                            "existing":!evidence["existing_conversation_id"].is_null(),
                        })
                    })
                    .collect::<Vec<_>>();
                assert_eq!(
                    result,
                    Ok(json!({"identities":expected})),
                    "{}",
                    case["name"]
                );
            } else {
                assert_eq!(result, Err("invalid_provider_history"), "{}", case["name"]);
            }
        }
    }

    #[test]
    fn unknown_or_wrong_scope_evidence_never_becomes_a_plan() {
        let input = cases()[0]["input"].clone();
        for key in SCOPE_KEYS
            .into_iter()
            .chain(["message_id", "normalized_provider_message_id"])
        {
            let mut changed = input.clone();
            changed["evidence"][0][key] = json!("foreign");
            assert_eq!(evaluate(&changed), Err("invalid_provider_history"), "{key}");
        }
        let mut missing = input.clone();
        missing["evidence"][0]
            .as_object_mut()
            .unwrap()
            .remove("existing_conversation_id");
        assert_eq!(evaluate(&missing), Err("invalid_provider_history"));
        let mut missing = input.clone();
        missing["evidence"] = json!([]);
        assert_eq!(evaluate(&missing), Err("invalid_provider_history"));
        let mut unknown = input.clone();
        unknown["evidence"][0]["existing_conversation_id"] = json!(false);
        assert_eq!(evaluate(&unknown), Err("invalid_provider_history"));
        let mut oversized = input.clone();
        oversized["items"][0]["text"] = json!("x".repeat(1_000_001));
        assert_eq!(evaluate(&oversized), Err("invalid_provider_history"));
    }
}
