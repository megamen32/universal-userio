//! Pure presentation of a mailbox identity and already-decoded mail text.
//! No mailbox selection, transport, header parsing, or provider authority.
use serde_json::{json, Value};

// Python str.strip/split additionally regard the four information-separator
// controls as whitespace. Match the existing presentation exactly.
fn python_space(ch: char) -> bool {
    ch.is_whitespace() || matches!(ch, '\u{1c}'..='\u{1f}')
}

pub(crate) fn evaluate(input: &Value) -> Option<Value> {
    if !crate::command::keys(input, &["identity", "subject", "body"]) {
        return None;
    }
    let identity = input["identity"].as_str()?;
    let subject = input["subject"].as_str()?.split(python_space)
        .filter(|word| !word.is_empty()).collect::<Vec<_>>().join(" ");
    let body = input["body"].as_str()?.trim_matches(python_space);
    let subject = if subject.is_empty() { "Без темы" } else { subject.as_str() };
    let body = if body.is_empty() { "Письмо без текстового содержимого." } else { body };
    Some(json!({"text":format!("Почтовый аккаунт: {identity}\nТема: {subject}\n\n{body}")}))
}

/// Reuse the exact existing accessible-text normalizer. The Gmail reader
/// has already filtered hidden elements and discarded markup and attributes.
pub(crate) fn normalize_visible_html(input: &Value) -> Option<Value> {
    if !crate::command::keys(input, &["visible_text"]) {
        return None;
    }
    let text = crate::search_html_text::normalize_text(input["visible_text"].as_str()?);
    Some(json!({"text": text}))
}

#[cfg(test)]
mod visible_html_tests {
    use super::*;
    #[test]
    fn exact_python_visible_line_break_and_space_behavior() {
        assert_eq!(normalize_visible_html(&json!({"visible_text":
            " First\u{a0}\t word \r\n\u{1c}line\u{85}next\u{2028}final "})),
            Some(json!({"text":"First word\nline\nnext\nfinal"})));
        assert_eq!(normalize_visible_html(&json!({"visible_text": " \t\r\n\u{1e}"})),
            Some(json!({"text":""})));
        assert_eq!(normalize_visible_html(&json!({"visible_text":false})), None);
        assert_eq!(normalize_visible_html(&json!({"visible_text":"fixture","extra":false})), None);
    }
}


/// Generic IMAP's decoded body has its own existing empty-text wording and
/// 50,000 Unicode codepoint cap. MIME selection, subject and IDs stay outside.
pub(crate) fn project_imap_body(input: &Value) -> Option<Value> {
    if !crate::command::keys(input, &["body"]) {
        return None;
    }
    let body: String = input["body"].as_str()?.trim_matches(python_space)
        .chars().take(50_000).collect();
    let body = if body.is_empty() { "[письмо без текста]" } else { body.as_str() };
    Some(json!({"text": body}))
}

#[cfg(test)]
mod imap_body_tests {
    use super::*;
    #[test]
    fn exact_generic_imap_empty_trim_and_unicode_cap() {
        for empty in ["", " \t\u{001c}\u{a0} "] {
            assert_eq!(project_imap_body(&json!({"body": empty})),
                Some(json!({"text": "[письмо без текста]"})));
        }
        let expected = "😀".repeat(50_000);
        let body = format!("\u{001f} {expected}é ");
        assert_eq!(project_imap_body(&json!({"body": body})), Some(json!({"text": expected})));
        assert_eq!(project_imap_body(&json!({"body": "  A  B  "})), Some(json!({"text": "A  B"})));
        assert_eq!(project_imap_body(&json!({"body": false})), None);
        assert_eq!(project_imap_body(&json!({"body": "", "extra": true})), None);
    }
}
