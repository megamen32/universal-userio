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

/// The opaque provider cursor advances only after the adapter has settled
/// every item in the batch and has not begun stopping. No cursor crosses this
/// pure effect-decision boundary.
pub(crate) fn advance_checkpoint(all_processed: bool, stopping: bool) -> bool {
    all_processed && !stopping
}

#[cfg(test)]
mod tests {
    use super::*;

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
