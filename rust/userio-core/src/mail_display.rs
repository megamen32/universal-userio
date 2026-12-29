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
