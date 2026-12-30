//! Lexical normalization of a single, already selected header value.
//! No duplicate-header selection, credential verification, identity, or
//! admission. The caller must enforce unambiguous selection before use.

/// Legacy stored-bearer spelling is case-sensitive and trims only after
/// the exact prefix. Python str.strip includes U+001C through U+001F.
/// The result is unverified borrowed text, including an empty value.
pub(super) fn stored_bearer_text(raw: &str) -> Option<&str> {
    raw.strip_prefix("Bearer ").map(|value| {
        value.trim_matches(|c: char| c.is_whitespace() || ('\u{1c}'..='\u{1f}').contains(&c))
    })
}
