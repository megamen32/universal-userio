//! Decisions after the original prepared receipt is consumed. This does not
//! authenticate a caller or create a QA admission; the existing callback does.
pub type VoiceSessionPolicy = (bool, bool, bool, bool, bool, bool, bool);

pub fn voice_session_policy(
    mode: Option<&str>,
    prepared: bool,
    qa: bool,
    host: bool,
    matrix: bool,
    provider: bool,
    dot: bool,
) -> VoiceSessionPolicy {
    let mode = mode.unwrap_or("");
    let guest = matches!(mode, "incoming_guest" | "qa_incoming") && !qa;
    let incoming = matches!(mode, "incoming" | "incoming_guest") || qa;
    let host_answered = prepared && host && matches!(mode, "incoming" | "incoming_guest");
    (
        guest,
        incoming,
        host_answered,
        host_answered && !guest,
        matches!(mode, "incoming" | "owner") && !provider && !qa && !matrix,
        host_answered && !qa && dot,
        host_answered && !provider,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn actual_host_provenance_and_explicit_provider_take_precedence() {
        assert_eq!(
            voice_session_policy(Some("incoming"), true, false, true, false, false, true),
            (false, true, true, true, true, true, true)
        );
        assert_eq!(
            voice_session_policy(Some("incoming"), true, false, false, false, false, true),
            (false, true, false, false, true, false, false)
        );
        assert_eq!(
            voice_session_policy(Some("incoming"), true, false, true, true, true, true),
            (false, true, true, true, false, true, false)
        );
        assert_eq!(
            voice_session_policy(
                Some("incoming_guest"),
                true,
                false,
                true,
                false,
                false,
                false
            ),
            (true, true, true, false, false, false, true)
        );
        assert_eq!(
            voice_session_policy(Some("qa_incoming"), true, false, false, false, false, false),
            (true, false, false, false, false, false, false)
        );
        assert_eq!(
            voice_session_policy(Some("qa_incoming"), true, true, false, false, false, false),
            (false, true, false, false, false, false, false)
        );
        assert_eq!(
            voice_session_policy(None, false, false, false, false, false, false),
            (false, false, false, false, false, false, false)
        );
    }
}
