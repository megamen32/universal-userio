//! Exact existing pure content relation from adapters.inbox_message_from_envelope.
//! Operates on already supplied decoded metadata and descriptor values. No
//! transcript retrieval, model call, content fetch, persistence or authority.
//! Result is only normalized text, never an acknowledgement or admission.
use crate::inbox_attachment_descriptors::Descriptor;
use crate::inbox_envelope_metadata::{
    python_trim, python_whitespace, raw_scalar_text, DecodeError, Metadata,
};
use serde_json::Value;
use std::collections::HashSet;

const CAP: usize = 65_536;
const TRANSCRIPT_HEADING: &str = "\n\n[Транскрипция]\n";

fn field<'a>(descriptor: &Descriptor<'a>, key: &str) -> Option<&'a Value> {
    descriptor
        .fields
        .iter()
        .find_map(|&(name, value)| (name == key).then_some(value))
}

fn cap(text: &str) -> String {
    text.chars().take(CAP).collect()
}

// Python re.IGNORECASE also matches dotted/dotless I and long s for ASCII
// i/s. The specific placeholder literals otherwise need simple case folding.
fn regex_fold(c: char) -> char {
    match c {
        '\u{0130}' | '\u{0131}' => 'i',
        '\u{017f}' => 's',
        _ => c.to_lowercase().next().unwrap_or(c),
    }
}

fn regex_equal(input: &str, literal: &str) -> bool {
    input
        .chars()
        .map(regex_fold)
        .eq(literal.chars().map(regex_fold))
}

/// The exact legacy bracket placeholder grammar, including Unicode whitespace.
/// No trim outside brackets: Telegram/MAX/SMS preserve their original spaces.
fn placeholder(body: &str) -> bool {
    let Some(inner) = body.strip_prefix('[').and_then(|v| v.strip_suffix(']')) else {
        return false;
    };
    let tokens: Vec<_> = inner
        .split(python_whitespace)
        .filter(|v| !v.is_empty())
        .collect();
    let kind = match tokens.as_slice() {
        [kind] => *kind,
        [provider, kind]
            if regex_equal(provider, "Telegram") || regex_equal(provider, "WhatsApp") =>
        {
            *kind
        }
        _ => return false,
    };
    ["audio", "voice", "аудио", "голосовое"]
        .iter()
        .any(|literal| regex_equal(kind, literal))
}

/// Only invokes the existing textual relation for an already present audio
/// or voice transcript. Preserve stable deduplication and the conditional
/// codepoint cap; unmodified or transcript-free body is never truncated.
pub(crate) fn normalize(
    metadata: &Metadata,
    body: Option<&Value>,
    attachments: &[Descriptor<'_>],
) -> Result<String, DecodeError> {
    let raw = raw_scalar_text(body, "")?;
    let body = if matches!(metadata.source.as_str(), "telegram" | "max" | "sms") {
        raw
    } else {
        python_trim(&raw).to_owned()
    };
    let mut seen = HashSet::new();
    let mut transcripts = Vec::new();
    for attachment in attachments {
        let kind = raw_scalar_text(field(attachment, "kind"), "")?.to_lowercase();
        if !matches!(kind.as_str(), "audio" | "voice") {
            continue;
        }
        let text = raw_scalar_text(field(attachment, "transcript"), "")?;
        let text = python_trim(&text);
        if !text.is_empty() && seen.insert(text.to_owned()) {
            transcripts.push(text.to_owned());
        }
    }
    if transcripts.is_empty() {
        return Ok(body);
    }
    let transcript = transcripts.join("\n\n");
    if body.is_empty() || placeholder(&body) || transcript.starts_with(&body) {
        return Ok(cap(&transcript));
    }
    if let Some((caption, after)) = body.split_once("\n\n") {
        if transcript.starts_with(after) {
            return Ok(cap(&format!("{caption}{TRANSCRIPT_HEADING}{transcript}")));
        }
    }
    if !body.contains(&transcript) {
        return Ok(cap(&format!("{body}{TRANSCRIPT_HEADING}{transcript}")));
    }
    Ok(body)
}

#[cfg(test)]
#[path = "inbox_content_normalization_tests.rs"]
mod tests;
