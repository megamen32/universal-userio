//! Pure Telemost stop decision from a matched authoritative GET receipt.
//! The caller owns the meeting binding and the actual stop/GET effects.

pub(crate) fn decide(acknowledged: bool, marker: &str, status: &str) -> Option<&'static str> {
    let active = matches!(status, "accepted" | "waiting" | "recording" | "finalizing");
    let terminal = matches!(
        status,
        "recorded" | "no_audio" | "failed" | "cancelled" | "expired"
    );
    if !(active || terminal || status == "unknown")
        || !matches!(marker, "missing" | "requested" | "not_requested")
    {
        return None;
    }
    Some(if marker == "requested" || terminal {
        "verified"
    } else if acknowledged && marker == "missing" {
        // Old worker: return its actual status without inventing a marker.
        "legacy_ack"
    } else if marker == "not_requested" && active {
        "retry"
    } else {
        "unverified"
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_modern_and_legacy_receipts() {
        for active in ["accepted", "waiting", "recording", "finalizing"] {
            assert_eq!(decide(false, "requested", active), Some("verified"));
            assert_eq!(decide(true, "missing", active), Some("legacy_ack"));
            assert_eq!(decide(false, "missing", active), Some("unverified"));
            assert_eq!(decide(false, "not_requested", active), Some("retry"));
            assert_eq!(decide(true, "not_requested", active), Some("retry"));
        }
        for terminal in ["recorded", "no_audio", "failed", "cancelled", "expired"] {
            assert_eq!(decide(false, "not_requested", terminal), Some("verified"));
        }
    }

    #[test]
    fn unknown_and_invalid_never_authorize_retry() {
        assert_eq!(
            decide(false, "not_requested", "unknown"),
            Some("unverified")
        );
        assert_eq!(decide(false, "missing", "unknown"), Some("unverified"));
        assert_eq!(decide(true, "missing", "unknown"), Some("legacy_ack"));
        assert_eq!(decide(false, "requested", "outside"), None);
        assert_eq!(decide(true, "outside", "recorded"), None);
    }
}
