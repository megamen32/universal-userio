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
    quiz: bool,
    correct_options: Vec<usize>,
    close_date: Option<i64>,
}

impl<'a> PollDraft<'a> {
    pub fn parse(input: &'a Value) -> Result<Self, &'static str> {
        if !keys(input, &["question", "options", "anonymous", "multiple_selection",
            "quiz", "correct_options", "close_date"]) {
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
        let quiz = input["quiz"].as_bool().ok_or("invalid_request")?;
        let mut correct_options = Vec::new();
        for index in input["correct_options"].as_array().ok_or("invalid_request")? {
            let index = index.as_u64().and_then(|n| usize::try_from(n).ok())
                .filter(|&n| n < options.len()).ok_or("invalid_request")?;
            if correct_options.last().is_some_and(|&last| last >= index) {
                return Err("invalid_request");
            }
            correct_options.push(index);
        }
        // A regular poll has no correct answers. For a quiz, use explicit
        // zero-based option indices in increasing order; no duplicate choices.
        if (quiz != !correct_options.is_empty())
            || (!multiple_selection && correct_options.len() > 1)
        {
            return Err("invalid_request");
        }
        // Absolute Unix seconds, or no deadline. The adapter verifies its
        // provider's current time/limit window before an approved dispatch.
        let close_date = if input["close_date"].is_null() { None } else {
            Some(input["close_date"].as_i64().filter(|&v| v > 0).ok_or("invalid_request")?)
        };
        Ok(Self { question, options, anonymous, multiple_selection, quiz, correct_options, close_date })
    }

    pub fn question(&self) -> &'a str { self.question }
    pub fn options(&self) -> &[&'a str] { &self.options }
    pub fn anonymous(&self) -> bool { self.anonymous }
    pub fn multiple_selection(&self) -> bool { self.multiple_selection }
    pub fn quiz(&self) -> bool { self.quiz }
    pub fn correct_options(&self) -> &[usize] { &self.correct_options }
    pub fn close_date(&self) -> Option<i64> { self.close_date }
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
            "quiz": false,
            "correct_options": [],
            "close_date": null,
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
        assert!(!draft.quiz());
        assert!(draft.correct_options().is_empty());
        assert_eq!(draft.close_date(), None);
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
        for name in ["anonymous", "multiple_selection", "quiz"] {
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
        assert!(PollDraft::parse(&input).is_err()); // missing correct choices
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

    #[test]
    fn quiz_correct_options_are_explicit_indices_and_close_date_is_preserved() {
        let mut input = fixture();
        input["quiz"] = json!(true);
        input["correct_options"] = json!([1]);
        input["close_date"] = json!(2_000_000_000i64);
        let draft = PollDraft::parse(&input).unwrap();
        assert!(draft.quiz());
        assert_eq!(draft.correct_options(), &[1]);
        assert_eq!(draft.close_date(), Some(2_000_000_000));
        input["multiple_selection"] = json!(true);
        input["correct_options"] = json!([0, 1]);
        assert_eq!(PollDraft::parse(&input).unwrap().correct_options(), &[0, 1]);
    }

    #[test]
    fn rejects_bad_quiz_indices_and_deadline_types() {
        for correct in [json!([]), json!([2]), json!([-1]), json!([0, 0]),
                        json!([1, 0]), json!(["1"]), json!([1.0])] {
            let mut input = fixture();
            input["quiz"] = json!(true);
            input["multiple_selection"] = json!(true);
            input["correct_options"] = correct;
            assert!(PollDraft::parse(&input).is_err());
        }
        let mut input = fixture();
        input["quiz"] = json!(true);
        input["correct_options"] = json!([0, 1]);
        assert!(PollDraft::parse(&input).is_err());
        input["quiz"] = json!(false);
        input["correct_options"] = json!([0]);
        assert!(PollDraft::parse(&input).is_err());
        for deadline in [json!(0), json!(-1), json!(1.5), json!("2000000000")] {
            let mut input = fixture();
            input["close_date"] = deadline;
            assert!(PollDraft::parse(&input).is_err());
        }
    }

}
