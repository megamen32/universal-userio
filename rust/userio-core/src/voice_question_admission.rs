//! Existing private question v1 admission parser, not authentication or a dial.
//! The caller supplies its already configured route, never a request-selected actor.
use crate::{search_provider_link::python312_alnum, search_raw_normalize::default_full_casefold};
use serde_json::{json, Value};
use std::collections::BTreeSet;
use unicode_general_category::{get_general_category, GeneralCategory};
use unicode_normalization::UnicodeNormalization;

type Refusal = (&'static str, &'static str);
fn refused(reason: &'static str) -> Refusal {
    ("refused", reason)
}
fn python_space(c: char) -> bool {
    c.is_whitespace() || ('\u{1c}'..='\u{1f}').contains(&c)
}
fn clean_text(raw: &str, limit: usize) -> String {
    use GeneralCategory::*;
    let filtered: String = raw
        .chars()
        .filter(|c| {
            python_space(*c)
                || !matches!(
                    get_general_category(*c),
                    Control | Format | Surrogate | PrivateUse | Unassigned
                )
        })
        .collect();
    let joined = filtered
        .split(python_space)
        .filter(|word| !word.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    if joined.chars().count() <= limit {
        return joined;
    }
    let prefix: String = joined.chars().take(limit - 1).collect();
    format!("{}…", prefix.trim_end_matches(python_space))
}
fn normalized_label(raw: &str) -> String {
    let folded = default_full_casefold(raw.nfkc(), raw.len()).replace('ё', "е");
    folded
        .split(|c| c != '_' && !python312_alnum(c))
        .filter(|word| !word.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}
fn identifier(value: &Value, reason: &'static str) -> Result<String, Refusal> {
    let s = value.as_str().ok_or_else(|| refused(reason))?;
    let mut chars = s.bytes();
    if s.len() > 128
        || !chars.next().is_some_and(|c| c.is_ascii_alphanumeric())
        || !chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, b':' | b'.' | b'_' | b'-'))
    {
        return Err(refused(reason));
    }
    Ok(s.into())
}
fn truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().is_some_and(|v| v != 0.),
        Value::String(s) => !s.is_empty(),
        Value::Array(a) => !a.is_empty(),
        Value::Object(o) => !o.is_empty(),
    }
}
fn choices(value: &Value) -> Result<Vec<(String, String)>, Refusal> {
    let values = value
        .as_array()
        .filter(|v| (1..=9).contains(&v.len()))
        .ok_or_else(|| refused("invalid choices"))?;
    let mut result = Vec::new();
    let mut seen_values = BTreeSet::new();
    let mut seen_labels = BTreeSet::new();
    for item in values {
        let (raw_value, raw_label) = match item {
            Value::String(s) => (Some(s.as_str()), Some(s.as_str())),
            Value::Object(_) => {
                let value = &item["value"];
                let label = &item["label"];
                (
                    value.as_str(),
                    if truthy(label) {
                        label.as_str()
                    } else {
                        value.as_str()
                    },
                )
            }
            _ => (None, None),
        };
        let (Some(raw_value), Some(raw_label)) = (raw_value, raw_label) else {
            return Err(refused("invalid choices"));
        };
        if raw_value.trim_matches(python_space).is_empty() || raw_value.chars().count() > 500 {
            return Err(refused("invalid choices"));
        }
        let label = clean_text(raw_label, 120);
        seen_values.insert(raw_value);
        seen_labels.insert(normalized_label(&label));
        result.push((raw_value.into(), label));
    }
    if seen_values.len() != result.len() || seen_labels.len() != result.len() {
        return Err(refused("ambiguous choices"));
    }
    Ok(result)
}
fn parse(payload: &Value, config: &Value) -> Result<Value, Refusal> {
    if config["enabled"].as_bool() != Some(true)
        || ["actor", "account_ref", "target_ref", "store_generation"]
            .iter()
            .any(|key| !config[*key].as_str().is_some_and(|value| !value.is_empty()))
    {
        return Err(refused("question_phone_disabled"));
    }
    if !payload.is_object() || payload["protocol"].as_str() != Some("noticeplace.question.v1") {
        return Err(refused("unsupported protocol"));
    }
    let expected = json!({"actor_id":config["actor"],"account_ref":config["account_ref"],"target_ref":config["target_ref"]});
    if payload["expected_binding"] != expected {
        return Err(("permission", "Notice Place expected binding mismatch"));
    }
    if payload["store_generation"] != config["store_generation"] {
        return Err(refused("store generation mismatch"));
    }
    let not_after = payload["not_after"]
        .as_f64()
        .filter(|v| v.is_finite() && *v > 0.)
        .ok_or_else(|| refused("invalid not_after"))?;
    let question = payload["question"]
        .as_str()
        .filter(|q| !q.trim_matches(python_space).is_empty() && q.chars().count() <= 2000)
        .ok_or_else(|| refused("invalid question"))?;
    let request_id = identifier(&payload["request_id"], "invalid request_id")?;
    let attempt_id = identifier(&payload["attempt_id"], "invalid attempt_id")?;
    let choices = choices(&payload["choices"])?;
    Ok(
        json!({"request_id":request_id,"attempt_id":attempt_id,"actor":config["actor"],
        "account_ref":config["account_ref"],"target_ref":config["target_ref"],"store_generation":config["store_generation"],
        "not_after":not_after,"question":clean_text(question,600),"choices":choices}),
    )
}
pub fn voice_question_admission(raw: &str, configuration: &str) -> String {
    let result = serde_json::from_str::<Value>(raw)
        .map_err(|_| refused("invalid question request"))
        .and_then(|payload| {
            serde_json::from_str::<Value>(configuration)
                .map_err(|_| refused("question_phone_disabled"))
                .and_then(|config| parse(&payload, &config))
        });
    match result {
        Ok(intent) => json!({"ok":true,"intent":intent}),
        Err((kind, reason)) => json!({"ok":false,"kind":kind,"reason":reason}),
    }
    .to_string()
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_unicode_and_scope() {
        let config = json!({"enabled":true,"actor":"owner","account_ref":"account","target_ref":"target","store_generation":"g"});
        let mut input = json!({"protocol":"noticeplace.question.v1","expected_binding":{"actor_id":"owner","account_ref":"account","target_ref":"target"},
            "store_generation":"g","not_after":10.,"question":" x\u{200d}\u{1c} y ","request_id":"r","attempt_id":"a",
            "choices":[{"value":"a","label":" Ａ "},{"value":"b","label":"Ёж"}]});
        let intent = parse(&input, &config).unwrap();
        assert_eq!(intent["question"], "x y");
        assert_eq!(intent["choices"][0][1], "Ａ");
        input["choices"][1]["label"] = json!("a");
        assert_eq!(
            parse(&input, &config).unwrap_err(),
            refused("ambiguous choices")
        );
        input["expected_binding"]["actor_id"] = json!("foreign");
        assert_eq!(
            parse(&input, &config).unwrap_err(),
            ("permission", "Notice Place expected binding mismatch")
        );
    }
}
