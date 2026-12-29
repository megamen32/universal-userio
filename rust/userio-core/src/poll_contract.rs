//! Language-independent, pure validation for a native poll draft.
//! No connector selection, authorization, delivery effects or capability declaration.
//! The existing durable approved-draft dispatch must own those steps.
//! Readback must correlate the provider message ID to that dispatch and verify
//! question, ordered option texts and requested flags before reporting success.
use crate::command::keys;
use serde_json::Value;
use std::collections::BTreeSet;

/// Validated request, borrowing labels from the JSON envelope without rewriting
/// their contents. Provider-specific length and count limits belong to the
/// selected connector, not to this common contract.
#[derive(PartialEq, Eq)]
pub struct PollDraft<'a> {
    question: &'a str,
    options: Vec<&'a str>,
    anonymous: bool,
    multiple_selection: bool,
}

impl<'a> PollDraft<'a> {
    pub fn parse(input: &'a Value) -> Result<Self, &'static str> {
        if !keys(input, &["question", "options", "anonymous", "multiple_selection"]) {
            return Err("invalid_request");
        }
        let question = nonblank(&input["question"])?;
        let rows = input["options"].as_array().ok_or("invalid_request")?;
        if rows.len() < 2 {
            return Err("invalid_request");
        }
        let mut seen = BTreeSet::new();
        let mut options = Vec::with_capacity(rows.len());
        for row in rows {
            // Use the existing poll read projection's option label shape,
            // but reject read-only vote totals and other unknown fields.
            if !keys(row, &["text"]) {
                return Err("invalid_request");
            }
            let label = nonblank(&row["text"])?;
            if !seen.insert(label.trim()) {
                return Err("invalid_request");
            }
            options.push(label);
        }
        let anonymous = input["anonymous"].as_bool().ok_or("invalid_request")?;
        let multiple_selection = input["multiple_selection"].as_bool().ok_or("invalid_request")?;
        Ok(Self { question, options, anonymous, multiple_selection })
    }

    pub fn question(&self) -> &'a str { self.question }
    pub fn options(&self) -> &[&'a str] { &self.options }
    pub fn anonymous(&self) -> bool { self.anonymous }
    pub fn multiple_selection(&self) -> bool { self.multiple_selection }
}

fn nonblank(value: &Value) -> Result<&str, &'static str> {
    value.as_str().filter(|s| !s.trim().is_empty()).ok_or("invalid_request")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn fixture() -> Value {
        json!({
            "question": " Какой вариант? ",
            "options": [{"text": "Первый"}, {"text": " الثاني 🚀 "}],
            "anonymous": true,
            "multiple_selection": false,
        })
    }

    #[test]
    fn valid_draft_preserves_unicode_whitespace_and_option_order() {
        let input = fixture();
        let draft = PollDraft::parse(&input).unwrap();
        assert_eq!(draft.question(), " Какой вариант? ");
        assert_eq!(draft.options(), &["Первый", " الثاني 🚀 "]);
        assert!(draft.anonymous());
        assert!(!draft.multiple_selection());
    }

    #[test]
    fn all_explicit_boolean_modes_round_trip_without_inference() {
        for anonymous in [false, true] {
            for multiple_selection in [false, true] {
                let mut input = fixture();
                input["anonymous"] = json!(anonymous);
                input["multiple_selection"] = json!(multiple_selection);
                let draft = PollDraft::parse(&input).unwrap();
                assert_eq!(draft.anonymous(), anonymous);
                assert_eq!(draft.multiple_selection(), multiple_selection);
            }
        }
    }

    #[test]
    fn rejects_missing_or_ambiguous_flags_and_extra_fields() {
        for name in ["anonymous", "multiple_selection"] {
            let mut input = fixture();
            input.as_object_mut().unwrap().remove(name);
            assert!(PollDraft::parse(&input).is_err());
            input[name] = json!("true");
            assert!(PollDraft::parse(&input).is_err());
            input[name] = json!(1);
            assert!(PollDraft::parse(&input).is_err());
        }
        let mut input = fixture();
        input["quiz"] = json!(true);
        assert!(PollDraft::parse(&input).is_err());
        let mut input = fixture();
        input["total_voters"] = json!(0);
        assert!(PollDraft::parse(&input).is_err());
    }

    #[test]
    fn rejects_empty_or_duplicate_options_and_read_only_votes() {
        for options in [
            json!([]),
            json!([{"text": "one"}]),
            json!([{"text": "one"}, {"text": "  "}]),
            json!([{"text": "one"}, {"text": " one "}]),
            json!([{"text": "one", "votes": 0}, {"text": "two"}]),
            json!(["one", "two"]),
            json!([{"text": "one"}, {"text": 2}]),
        ] {
            let mut input = fixture();
            input["options"] = options;
            assert!(PollDraft::parse(&input).is_err());
        }
        for question in [json!(""), json!(" \t "), json!(null), json!(42)] {
            let mut input = fixture();
            input["question"] = question;
            assert!(PollDraft::parse(&input).is_err());
        }
    }
}
