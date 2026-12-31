//! Ordinary VK message display body. No provider, account or media authority.
use crate::command::keys;
use serde_json::{json, Value};

fn project(text: &str, has_attachments: bool) -> Option<String> {
    if !text.is_empty() {
        Some(text.chars().take(50_000).collect())
    } else if has_attachments {
        Some("[Вложение VK]".to_owned())
    } else {
        None
    }
}

pub(crate) fn evaluate(input: &Value) -> Result<Value, &'static str> {
    if !keys(input, &["text", "has_attachments"]) {
        return Err("invalid_input");
    }
    let (Some(text), Some(has_attachments)) = (
        input["text"].as_str(), input["has_attachments"].as_bool(),
    ) else {
        return Err("invalid_input");
    };
    Ok(json!({"body": project(text, has_attachments)}))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn legacy_body_presence_placeholder_and_unicode_scalar_limit() {
        assert_eq!(project("", false), None);
        assert_eq!(project("", true).as_deref(), Some("[Вложение VK]"));
        assert_eq!(project("   ", true).as_deref(), Some("   "));
        assert_eq!(project(&"я🙂".repeat(25_001), false).unwrap(), "я🙂".repeat(25_000));
    }

    #[test]
    fn command_rejects_non_boolean_attachment_fact() {
        assert_eq!(evaluate(&json!({"text":"", "has_attachments":1})), Err("invalid_input"));
    }
}
