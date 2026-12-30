//! Pure presentation fields from Python search._hit / deep_link.
//! Inputs are already scoped, trusted row strings and already-rendered text.
//! No HTML interpretation, score/ranking, provider link, route, access check or
//! navigation. A link is display text, never an authorization decision.

const DEFAULT_WEB_BASE: &str = "https://msg.bezrabotnyi.com";

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SearchPresentation {
    pub(crate) channel: String,
    pub(crate) snippet: String,
    pub(crate) deep_link: String,
}

pub(crate) fn channel(source: &str) -> &str {
    let prefix = source.split_once(':').map_or(source, |(prefix, _)| prefix);
    if matches!(prefix, "gmail" | "mail" | "email" | "telegram" | "vk" |
                "max" | "sms" | "chatgpt" | "whatsapp" | "matrix") {
        prefix
    } else {
        source
    }
}

/// Python urllib.parse.quote's default safe slash plus unreserved ASCII.
/// Percent-encode UTF-8 bytes only; this deliberately retains the existing
/// display-link semantics and does not normalize or visit the resulting URL.
fn quote(value: &str) -> String {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let mut result = String::new();
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~' | b'/') {
            result.push(char::from(byte));
        } else {
            result.push('%');
            result.push(char::from(HEX[usize::from(byte >> 4)]));
            result.push(char::from(HEX[usize::from(byte & 15)]));
        }
    }
    result
}

fn deep_link(conversation_id: &str, message_id: &str, trusted_base_url: &str) -> String {
    let base = if trusted_base_url.is_empty() { DEFAULT_WEB_BASE } else { trusted_base_url };
    let mut result = format!("{}/app/chat/{}", base.trim_end_matches('/'), quote(conversation_id));
    if !message_id.is_empty() {
        result.push_str("?m=");
        result.push_str(&quote(message_id));
    }
    result
}

pub(crate) fn project_search_presentation(
    source: &str,
    conversation_id: &str,
    message_id: &str,
    already_rendered_snippet: &str,
    trusted_base_url: &str,
) -> SearchPresentation {
    SearchPresentation {
        channel: channel(source).to_owned(),
        // Python str[:300] counts Unicode codepoints, not bytes or graphemes.
        snippet: already_rendered_snippet.chars().take(300).collect(),
        deep_link: deep_link(conversation_id, message_id, trusted_base_url),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;

    #[test]
    fn exact_existing_python_search_presentation_reference() {
        let cases: Value = serde_json::from_str(include_str!(
            "../tests/fixtures/search_presentation.json"
        )).unwrap();
        for case in cases.as_array().unwrap() {
            let input = &case["input"];
            let result = project_search_presentation(
                input["source"].as_str().unwrap(), input["conversation_id"].as_str().unwrap(),
                input["message_id"].as_str().unwrap(), input["body"].as_str().unwrap(),
                input["base_url"].as_str().unwrap(),
            );
            assert_eq!(result.channel, case["expected"]["channel"].as_str().unwrap(), "{}", case["name"]);
            assert_eq!(result.snippet, case["expected"]["snippet"].as_str().unwrap(), "{}", case["name"]);
            assert_eq!(result.deep_link, case["expected"]["deep_link"].as_str().unwrap(), "{}", case["name"]);
        }
    }
}
