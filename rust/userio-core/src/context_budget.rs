//! Model-neutral context budget. Python passes its already-coerced and
//! stripped string to preserve Python lexical semantics exactly.
pub fn estimated_tokens(text: &str) -> usize {
    let (mut ascii, mut other) = (0usize, 0usize);
    for character in text.chars() {
        if character.is_ascii() {
            ascii += 1;
        } else {
            other += 1;
        }
    }
    ascii.div_ceil(3) + other
}

/// Longest Unicode-codepoint prefix whose same token estimate fits the limit.
/// Token cost is monotonic, so walk once instead of rescanning prefixes.
pub fn prefix_for_tokens(text: &str, limit: usize) -> &str {
    if limit == 0 {
        return "";
    }
    let (mut ascii, mut other, mut end) = (0usize, 0usize, 0usize);
    for (offset, character) in text.char_indices() {
        if character.is_ascii() {
            ascii += 1;
        } else {
            other += 1;
        }
        if ascii.div_ceil(3) + other > limit {
            break;
        }
        end = offset + character.len_utf8();
    }
    &text[..end]
}
