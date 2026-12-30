//! Final lexical stage of existing Python search.normalize.
//! Caller must supply exact Unicode 15 NFKC then default full casefold text.
//! No raw normalization fallback, SQL, phone lookup, or provider operation.
//! The phone pattern is only presentation normalization of synthetic text.

use crate::search_provider_link::python312_alnum;
use unicode_general_category::{get_general_category, GeneralCategory};

fn decimal(ch: char) -> bool {
    get_general_category(ch) == GeneralCategory::DecimalNumber
}

fn phone_inner(ch: char) -> bool {
    decimal(ch) || matches!(ch, ' ' | '(' | ')' | '-')
}

/// Python re.sub(r"\+?\d[\d ()-]{5,}\d", digits_only, text).
/// Leftmost nonoverlapping and greedy through the last digit of each eligible
/// run, retaining the exact original decimal codepoints (never ASCII coercion).
/// Scans each candidate run once, avoiding repeated work for short failures.
fn fold_phone_format(text: &str) -> String {
    let chars: Vec<_> = text.chars().collect();
    let mut result = String::with_capacity(text.len());
    let mut pos = 0;
    while pos < chars.len() {
        let start = if decimal(chars[pos]) {
            pos
        } else if chars[pos] == '+' && chars.get(pos + 1).copied().is_some_and(decimal) {
            pos + 1
        } else {
            result.push(chars[pos]);
            pos += 1;
            continue;
        };
        let mut last_digit = start;
        let mut end = start + 1;
        while end < chars.len() && phone_inner(chars[end]) {
            if decimal(chars[end]) {
                last_digit = end;
            }
            end += 1;
        }
        // First digit + at least five allowed chars + closing digit.
        if last_digit - start >= 6 {
            result.extend(
                chars[start..=last_digit]
                    .iter()
                    .copied()
                    .filter(|ch| decimal(*ch)),
            );
            pos = last_digit + 1;
        } else {
            // No later start in this same eligible run can have a longer
            // span before its final digit. Preserve the full failed run.
            result.extend(chars[pos..end].iter().copied());
            pos = end;
        }
    }
    result
}

/// Python's final replace, phone fold, then ' '.join(re.findall(r"\w+", text)).
/// Word characters are underscore or Unicode letters/numbers, not the broader
/// Rust Alphabetic/Word property. Do not retain other combining marks.
pub(crate) fn prepare_lexical_tail(nfkc_casefolded: &str) -> String {
    let replaced = nfkc_casefolded.replace('ё', "е");
    let folded = fold_phone_format(&replaced);
    let mut result = String::with_capacity(folded.len());
    let mut in_word = false;
    for ch in folded.chars() {
        if ch == '_' || python312_alnum(ch) {
            if !in_word && !result.is_empty() {
                result.push(' ');
            }
            result.push(ch);
            in_word = true;
        } else {
            in_word = false;
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;

    #[test]
    fn exact_existing_python_phone_and_word_stage() {
        let cases: Value =
            serde_json::from_str(include_str!("../tests/fixtures/search_lexical_tail.json"))
                .unwrap();
        for case in cases.as_array().unwrap() {
            let input = case["nfkc_casefolded"].as_str().unwrap();
            assert_eq!(
                fold_phone_format(&input.replace('ё', "е")),
                case["phone_folded"].as_str().unwrap(),
                "{}",
                case["name"]
            );
            assert_eq!(
                prepare_lexical_tail(input),
                case["expected"].as_str().unwrap(),
                "{}",
                case["name"]
            );
        }
    }
}
