//! Shared post-normalization search query preparation from the existing Python
//! search_messages and search_conversations. The raw NFKC/casefold/phone regex
//! normalizer is deliberately still required at the trusted caller boundary.
//! No SQL execution, auth, ranking change or unindexed fallback is provided.

use crate::{search_distance::fts_terms, search_provider_link::python312_alnum};

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct PreparedSearchTerms<'a> {
    pub(crate) text: &'a str,
    pub(crate) tokens: Vec<&'a str>,
    pub(crate) exact_match: String,
    pub(crate) fuzzy_match: String,
}

impl PreparedSearchTerms<'_> {
    /// Valid all-short legacy queries still need a separately verified bounded
    /// unindexed read. The current indexed-only consumer must refuse that
    /// unsupported path, not convert it to no results.
    pub(crate) fn requires_unindexed(&self) -> bool {
        self.exact_match.is_empty()
    }
}

/// Mirror normalize(query)[:256] and split(). Input must already be the
/// normalized lexical string (word tokens separated by a single ASCII space).
/// Only validate the relevant prefix: the old route discards everything past
/// its 256 Unicode scalar limit, possibly leaving a trailing separator.
pub(crate) fn prepare_normalized_query(
    normalized: &str,
) -> Result<Option<PreparedSearchTerms<'_>>, &'static str> {
    let end = normalized.char_indices().nth(256).map(|(index, _)| index);
    let text = &normalized[..end.unwrap_or(normalized.len())];
    if text.starts_with(' ')
        || text.contains("  ")
        || (end.is_none() && text.ends_with(' '))
        || text
            .chars()
            .any(|ch| ch != ' ' && ch != '_' && !python312_alnum(ch))
    {
        return Err("invalid normalized search query");
    }
    let tokens: Vec<_> = text.split(' ').filter(|token| !token.is_empty()).collect();
    if tokens.is_empty() || text.chars().count() < 2 {
        return Ok(None);
    }
    let (exact_match, fuzzy_match) = fts_terms(&tokens);
    Ok(Some(PreparedSearchTerms {
        text,
        tokens,
        exact_match,
        fuzzy_match,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;

    #[test]
    fn exact_existing_python_prepared_query_reference() {
        let cases: Value = serde_json::from_str(include_str!(
            "../tests/fixtures/search_normalized_terms.json"
        ))
        .unwrap();
        for case in cases.as_array().unwrap() {
            let got = prepare_normalized_query(case["normalized"].as_str().unwrap()).unwrap();
            let expected = &case["expected"];
            if expected.is_null() {
                assert!(got.is_none(), "{}", case["name"]);
                continue;
            }
            let got = got.unwrap();
            assert_eq!(
                got.text,
                expected["text"].as_str().unwrap(),
                "{}",
                case["name"]
            );
            assert_eq!(
                got.tokens,
                expected["tokens"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|token| token.as_str().unwrap())
                    .collect::<Vec<_>>(),
                "{}",
                case["name"]
            );
            assert_eq!(
                got.exact_match,
                expected["exact"].as_str().unwrap(),
                "{}",
                case["name"]
            );
            assert_eq!(
                got.fuzzy_match,
                expected["fuzzy"].as_str().unwrap(),
                "{}",
                case["name"]
            );
            assert_eq!(
                got.requires_unindexed(),
                expected["requires_unindexed"].as_bool().unwrap()
            );
        }
    }

    #[test]
    fn raw_or_noncanonical_lexical_input_is_not_silently_prepared() {
        for value in [
            " p",
            "p ",
            "foo  bar",
            "foo\tbar",
            "a\u{0345}",
            "x\"y",
            "x:y",
        ] {
            assert_eq!(
                prepare_normalized_query(value),
                Err("invalid normalized search query")
            );
        }
        // Old normalization yields valid short-only queries; no exact trigram
        // does not imply no search results.
        assert!(prepare_normalized_query("ab cd")
            .unwrap()
            .unwrap()
            .requires_unindexed());
        assert_eq!(prepare_normalized_query("é"), Ok(None));
    }
}
