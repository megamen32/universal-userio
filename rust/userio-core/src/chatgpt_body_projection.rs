//! Presentation only: decoded ChatGPT message text parts and attachment labels.
//! No message identity, role, account, provider request or raw mapping here.
use serde_json::{json, Value};

pub(crate) fn project_body(input: &Value) -> Result<Value, &'static str> {
    if !crate::command::keys(input, &["parts"]) {
        return Err("invalid_request");
    }
    let parts = input["parts"].as_array().ok_or("invalid_request")?;
    let mut rendered = Vec::with_capacity(parts.len());
    for part in parts {
        if crate::command::keys(part, &["text"]) {
            rendered.push(part["text"].as_str().ok_or("invalid_request")?.to_owned());
        } else if crate::command::keys(part, &["content_type"]) {
            let label = part["content_type"].as_str().ok_or("invalid_request")?;
            rendered.push(format!("[{label}]"));
        } else {
            return Err("invalid_request");
        }
    }
    let body = rendered.join(" ");
    // Python str.strip includes the four ASCII information separators.
    let strip = |c: char| c.is_whitespace() || matches!(c, '\u{001c}'..='\u{001f}');
    Ok(json!(body.trim_matches(strip).chars().take(8_000).collect::<String>()))
}
