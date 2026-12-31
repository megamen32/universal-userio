//! Pure existing refresh row structural checks. Selected legacy caller
//! projects only types/lengths and the already scoped message coordinates.
//! No body, media refs, author value, poll aggregate, read authority, receipt
//! or persistence effect crosses this particular gate.
use serde_json::{json, Value};

const SCOPE: [&str; 4] = ["account_ref", "conversation_id", "peer_id", "channel"];
const SOURCE: [&str; 7] = [
    "account_ref",
    "conversation_id",
    "peer_id",
    "channel",
    "message_id",
    "provider_message_id",
    "direction",
];
fn exact_keys(value: &Value, keys: &[&str]) -> bool {
    value
        .as_object()
        .is_some_and(|obj| obj.len() == keys.len() && keys.iter().all(|key| obj.contains_key(*key)))
}
fn bounded_nonempty(value: &Value, max: usize) -> Option<&str> {
    value
        .as_str()
        .filter(|s| !s.is_empty() && s.chars().count() <= max)
}
fn string_chars(value: &Value) -> Option<u64> {
    value
        .as_str()
        .and_then(|s| u64::try_from(s.chars().count()).ok())
}
fn optional_string(object: &Value, key: &str) -> bool {
    object.get(key).is_none_or(Value::is_string)
}
pub(super) struct RowShape<'a> {
    source: &'a Value,
    author_id_chars: Option<u64>,
    text_chars: Option<u64>,
    media_count: Option<u64>,
    reply_to_is_string: bool,
    thread_id_is_string: bool,
    at: &'a Value,
}
impl<'a> RowShape<'a> {
    /// Existing private full-plan caller still owns raw-item shape. Use the
    /// same validation logic without changing legacy evidence ordering.
    pub(super) fn from_item(item: &'a Value) -> Option<Self> {
        let source = &item["source"];
        let author = &item["author"];
        if !item.is_object() || !source.is_object() || !author.is_object() {
            return None;
        }
        Some(Self {
            source,
            author_id_chars: string_chars(&author["id"]),
            text_chars: string_chars(&item["text"]),
            media_count: item["media"]
                .as_array()
                .and_then(|a| u64::try_from(a.len()).ok()),
            reply_to_is_string: optional_string(source, "reply_to_provider_message_id"),
            thread_id_is_string: optional_string(source, "thread_id"),
            at: &item["at"],
        })
    }
    fn from_observation(input: &'a Value) -> Option<Self> {
        if !exact_keys(&input["source"], &SOURCE) {
            return None;
        }
        let nullable_count = |v: &Value| {
            if v.is_null() {
                Some(None)
            } else {
                v.as_u64().map(Some)
            }
        };
        Some(Self {
            source: &input["source"],
            author_id_chars: nullable_count(&input["author_id_chars"])?,
            text_chars: nullable_count(&input["text_chars"])?,
            media_count: nullable_count(&input["media_count"])?,
            reply_to_is_string: input["reply_to_is_string"].as_bool()?,
            thread_id_is_string: input["thread_id_is_string"].as_bool()?,
            at: &input["at"],
        })
    }
    pub(super) fn validate(&self, scope: &Value) -> Option<(&'a str, &'a str)> {
        if !SCOPE.iter().all(|key| {
            scope[*key].as_str().is_some_and(|s| !s.is_empty()) && self.source[*key] == scope[*key]
        }) {
            return None;
        }
        let message_id = bounded_nonempty(&self.source["message_id"], 512)?;
        let provider_message_id = bounded_nonempty(&self.source["provider_message_id"], 256)?;
        if !self.author_id_chars.is_some_and(|n| (1..=512).contains(&n))
            || !self.text_chars.is_some_and(|n| n <= 1_000_000)
            || !self.media_count.is_some_and(|n| n <= 100)
            || !matches!(
                self.source["direction"].as_str(),
                Some("incoming" | "outgoing" | "system")
            )
            || !self.reply_to_is_string
            || !self.thread_id_is_string
            || !self.at.as_f64().is_some_and(|n| n.is_finite() && n > 0.)
        {
            return None;
        }
        Some((message_id, provider_message_id))
    }
}
/// Dedicated structural result, never a provider receipt. The actual
/// selected caller still performs its own exact canonical provider-id and
/// current stored conversation checks before passive import.
pub(crate) fn evaluate(input: &Value) -> Result<Value, &'static str> {
    if !exact_keys(
        input,
        &[
            "scope",
            "source",
            "author_id_chars",
            "text_chars",
            "media_count",
            "reply_to_is_string",
            "thread_id_is_string",
            "at",
        ],
    ) || !exact_keys(&input["scope"], &SCOPE)
    {
        return Err("invalid_request");
    }
    Ok(
        json!({"valid":RowShape::from_observation(input).is_some_and(|shape|shape.validate(&input["scope"]).is_some())}),
    )
}
#[cfg(test)]
#[path = "live_history_row_shape_tests.rs"]
mod tests;
