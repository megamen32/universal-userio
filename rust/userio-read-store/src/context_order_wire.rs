//! Private ordered serialization of the existing scoped context projection.
//! A bool-only persisted object is the supported wire shape. Duplicate keys,
//! malformed JSON, non-object or non-boolean dynamic values are unavailable;
//! the existing generic display projection retains its historical behavior.
use super::{ContextPreferenceError, Preferences, CACHE_CHANNELS, CACHE_KINDS};
use serde::de::{self, MapAccess, Visitor};
use serde_json::Value;
use std::{collections::BTreeSet, fmt};

struct BooleanEntries(Vec<(String, bool)>);
impl<'de> serde::Deserialize<'de> for BooleanEntries {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Ordered;
        impl<'de> Visitor<'de> for Ordered {
            type Value = BooleanEntries;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a unique-key boolean object")
            }
            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                let mut entries = Vec::new();
                let mut seen = BTreeSet::new();
                while let Some((key, value)) = map.next_entry::<String, bool>()? {
                    if !seen.insert(key.clone()) {
                        return Err(de::Error::custom("duplicate context flag"));
                    }
                    entries.push((key, value));
                }
                Ok(BooleanEntries(entries))
            }
        }
        deserializer.deserialize_map(Ordered)
    }
}

fn unavailable() -> ContextPreferenceError {
    ContextPreferenceError::UnverifiedFlagObject
}

fn ordered_flags(
    raw: Option<&str>,
    defaults: &[(&str, bool)],
    projected: &Value,
) -> Result<String, ContextPreferenceError> {
    let mut ordered: Vec<_> = defaults
        .iter()
        .map(|(key, value)| ((*key).to_owned(), *value))
        .collect();
    if let Some(raw) = raw {
        let BooleanEntries(entries) = serde_json::from_str(raw).map_err(|_| unavailable())?;
        for (key, value) in entries {
            if let Some(entry) = ordered.iter_mut().find(|entry| entry.0 == key) {
                entry.1 = value;
            } else {
                ordered.push((key, value));
            }
        }
    }
    // Same exact projection, never new flags or values from a second source.
    let map = projected.as_object().ok_or_else(unavailable)?;
    if map.len() != ordered.len()
        || ordered
            .iter()
            .any(|(key, value)| map.get(key).and_then(Value::as_bool) != Some(*value))
    {
        return Err(unavailable());
    }
    let mut encoded = Vec::with_capacity(ordered.len());
    for (key, value) in ordered {
        let key = serde_json::to_string(&key).map_err(|_| unavailable())?;
        encoded.push(format!("{key}: {value}"));
    }
    Ok(format!("{{{}}}", encoded.join(", ")))
}

pub(super) fn ordered_context_wire(
    raw: &Preferences,
    projection: &Value,
) -> Result<Vec<u8>, ContextPreferenceError> {
    let context = projection
        .get("context")
        .and_then(Value::as_object)
        .ok_or_else(unavailable)?;
    let mut fields = Vec::with_capacity(9);
    for key in [
        "message_count",
        "max_message_count",
        "token_budget",
        "max_token_budget",
        "summary_token_budget",
        "summary_retention_days",
    ] {
        let number = context
            .get(key)
            .and_then(Value::as_u64)
            .ok_or_else(unavailable)?;
        fields.push(format!("\"{key}\": {number}"));
    }
    for (key, stored_key, defaults) in [
        ("cache_channels", "summary_cache_channels", CACHE_CHANNELS),
        (
            "cache_conversation_kinds",
            "summary_cache_conversation_kinds",
            CACHE_KINDS,
        ),
    ] {
        let encoded = ordered_flags(
            raw.get(stored_key).map(String::as_str),
            defaults,
            context.get(key).ok_or_else(unavailable)?,
        )?;
        fields.push(format!("\"{key}\": {encoded}"));
    }
    let models = context
        .get("models")
        .and_then(Value::as_object)
        .ok_or_else(unavailable)?;
    let text = serde_json::to_string(
        models
            .get("text")
            .and_then(Value::as_str)
            .ok_or_else(unavailable)?,
    )
    .map_err(|_| unavailable())?;
    let image = serde_json::to_string(
        models
            .get("image")
            .and_then(Value::as_str)
            .ok_or_else(unavailable)?,
    )
    .map_err(|_| unavailable())?;
    if models.len() != 2 || context.len() != 9 || projection.as_object().map(|v| v.len()) != Some(1)
    {
        return Err(unavailable());
    }
    fields.push(format!(
        "\"models\": {{\"text\": {text}, \"image\": {image}}}"
    ));
    Ok(format!("{{\"context\": {{{}}}}}", fields.join(", ")).into_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn exact_order_override_and_unicode_extra_keys() {
        let defaults = &[("a", true), ("b", false)];
        let projected = json!({"a":false,"b":false,"Я":true,"z":false});
        assert_eq!(
            ordered_flags(
                Some(r#"{"Я":true,"a":false,"z":false}"#),
                defaults,
                &projected
            )
            .unwrap(),
            r#"{"a": false, "b": false, "Я": true, "z": false}"#
        );
        for bad in [r#"{"a":true,"\u0061":false}"#, r#"{"a":null}"#, "[]", "{"] {
            assert!(ordered_flags(Some(bad), defaults, &projected).is_err());
        }
    }
}
