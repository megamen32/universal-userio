//! Decide the next intake step only after the actual Matrix account, caller
//! and one-to-one room admission. Receipt existence is a separate observed
//! local fact, never a new call or account permission.

pub(crate) fn plan(
    eligibility: &str,
    receipt_present: bool,
    stopping: bool,
) -> Option<&'static str> {
    if !matches!(eligibility, "eligible" | "expired") {
        return None;
    }
    Some(if stopping {
        "stop"
    } else if receipt_present {
        // The established receipt may need local projection, even if expired.
        "project_previous"
    } else if eligibility == "expired" {
        "refuse"
    } else {
        "claim"
    })
}

/// Only a receipt already obtained from the existing trusted answer path is
/// examined here. These facts establish speech/cleanup, not a new identity,
/// a request completion or archive admission.
pub(crate) struct AnswerReceiptFacts<'a> {
    pub kind: Option<&'a str>,
    pub state: Option<&'a str>,
    pub call_id: Option<&'a str>,
    pub turns: Option<u64>,
    pub text: Option<&'a str>,
    pub cleanup: Option<bool>,
    pub speech: Option<bool>,
}

pub(crate) fn verify_answer_receipt(receipt: AnswerReceiptFacts<'_>, engine_call_id: &str) -> bool {
    receipt.kind == Some("receipt")
        && receipt.state == Some("answered")
        && receipt.call_id == Some(engine_call_id)
        && receipt.turns.is_some_and(|turns| turns > 0)
        && receipt.text.is_some_and(|text| {
            // Python str.strip includes the four ASCII information separators.
            text.chars()
                .any(|c| !c.is_whitespace() && !matches!(c, '\u{001c}'..='\u{001f}'))
        })
        && receipt.cleanup == Some(true)
        && receipt.speech == Some(true)
}

/// The opaque provider cursor advances only after the adapter has settled
/// every item in the batch and has not begun stopping. No cursor crosses this
/// pure effect-decision boundary.
pub(crate) fn advance_checkpoint(all_processed: bool, stopping: bool) -> bool {
    all_processed && !stopping
}

#[cfg(test)]
mod tests {
    use super::*;

    fn valid_answer() -> AnswerReceiptFacts<'static> {
        AnswerReceiptFacts {
            kind: Some("receipt"),
            state: Some("answered"),
            call_id: Some("engine"),
            turns: Some(1),
            text: Some("synthetic"),
            cleanup: Some(true),
            speech: Some(true),
        }
    }

    #[test]
    fn exact_bound_receipt_requires_both_observed_acks_and_nonblank_speech() {
        assert!(verify_answer_receipt(valid_answer(), "engine"));
        assert!(!verify_answer_receipt(valid_answer(), "foreign"));
        for receipt in [
            AnswerReceiptFacts {
                kind: None,
                ..valid_answer()
            },
            AnswerReceiptFacts {
                state: Some("unanswered"),
                ..valid_answer()
            },
            AnswerReceiptFacts {
                turns: Some(0),
                ..valid_answer()
            },
            AnswerReceiptFacts {
                turns: None,
                ..valid_answer()
            },
            AnswerReceiptFacts {
                text: Some(" \u{001f}\u{0085}"),
                ..valid_answer()
            },
            AnswerReceiptFacts {
                text: None,
                ..valid_answer()
            },
            AnswerReceiptFacts {
                cleanup: Some(false),
                ..valid_answer()
            },
            AnswerReceiptFacts {
                speech: None,
                ..valid_answer()
            },
        ] {
            assert!(!verify_answer_receipt(receipt, "engine"));
        }
    }

    #[test]
    fn only_a_settled_nonstopping_batch_advances() {
        assert!(advance_checkpoint(true, false));
        assert!(!advance_checkpoint(false, false));
        assert!(!advance_checkpoint(true, true));
        assert!(!advance_checkpoint(false, true));
    }

    #[test]
    fn only_a_fresh_unclaimed_admitted_call_can_proceed() {
        assert_eq!(plan("eligible", false, false), Some("claim"));
        assert_eq!(plan("expired", false, false), Some("refuse"));
        assert_eq!(plan("expired", true, false), Some("project_previous"));
        assert_eq!(plan("eligible", true, false), Some("project_previous"));
        assert_eq!(plan("eligible", false, true), Some("stop"));
        assert_eq!(plan("expired", true, true), Some("stop"));
        assert_eq!(plan("room_not_one_to_one", false, false), None);
    }
}
