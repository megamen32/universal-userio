//! Native raw search normalization matching production Python 3.12 Unicode15.
//! NFKC must precede default full casefold (not lowercasing, not NFKC_Casefold).
//! The existing lexical tail handles ё, phone presentation, and word tokens.
//! Accepts only actual text supplied by caller, not arbitrary Python object
//! coercion. No SQL, authority, provider lookup, or ranking.

use crate::{
    search_casefold_table::DEFAULT_FULL_CASE_FOLD, search_lexical_tail::prepare_lexical_tail,
};
use unicode_normalization::UnicodeNormalization;

/// Reuse the pinned default full casefold without deciding whether a caller
/// requires NFKC. Search and contact identity have different normalization.
pub(crate) fn default_full_casefold(chars: impl Iterator<Item = char>, capacity: usize) -> String {
    let mut result = String::with_capacity(capacity);
    for ch in chars {
        match DEFAULT_FULL_CASE_FOLD.binary_search_by_key(&ch, |entry| entry.0) {
            Ok(index) => result.push_str(DEFAULT_FULL_CASE_FOLD[index].1),
            Err(_) => result.push(ch),
        }
    }
    result
}

fn nfkc_full_casefold(raw: &str) -> String {
    default_full_casefold(raw.nfkc(), raw.len())
}

pub fn normalize_search_text(raw: &str) -> String {
    prepare_lexical_tail(&nfkc_full_casefold(raw))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;

    #[test]
    fn exact_pinned_unicode_version_and_casefold_shape() {
        assert_eq!(unicode_normalization::UNICODE_VERSION, (15, 0, 0));
        assert_eq!(DEFAULT_FULL_CASE_FOLD.len(), 1530);
        assert!(DEFAULT_FULL_CASE_FOLD
            .windows(2)
            .all(|pair| pair[0].0 < pair[1].0));
        assert_eq!(
            nfkc_full_casefold("Straße ＴＥＳＴ ﬃ İ Σς"),
            "strasse test ffi i\u{0307} σσ"
        );
        // Default full folding must not use Turkic mappings; Cherokee folds
        // to uppercase rather than Rust's ordinary lowercase behavior.
        assert_eq!(nfkc_full_casefold("I İ Ꭰ ꭰ"), "i i\u{0307} Ꭰ Ꭰ");
    }

    #[test]
    fn full_raw_existing_python_reference() {
        let cases: Value =
            serde_json::from_str(include_str!("../tests/fixtures/search_lexical_tail.json"))
                .unwrap();
        for case in cases.as_array().unwrap() {
            let raw = case["raw"].as_str().unwrap();
            assert_eq!(
                nfkc_full_casefold(raw),
                case["nfkc_casefolded"].as_str().unwrap(),
                "{}",
                case["name"]
            );
            assert_eq!(
                normalize_search_text(raw),
                case["expected"].as_str().unwrap(),
                "{}",
                case["name"]
            );
        }
        let cases: Value = serde_json::from_str(include_str!(
            "../tests/fixtures/search_normalized_terms.json"
        ))
        .unwrap();
        for case in cases.as_array().unwrap() {
            assert_eq!(
                normalize_search_text(case["raw"].as_str().unwrap()),
                case["normalized"].as_str().unwrap(),
                "{}",
                case["name"]
            );
        }
    }
}
