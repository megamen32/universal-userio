//! Existing engine startup from consumed per-call policy. No factory, provider
//! lookup, credentials, listener or caller authority is created here.
pub type VoiceEnginePlan = (&'static str, bool, bool, bool, bool, bool);

#[allow(clippy::too_many_arguments)]
pub fn voice_engine_plan(
    mode: Option<&str>,
    prepared: bool,
    guest: bool,
    qa: bool,
    incoming: bool,
    context: bool,
    session: bool,
    fast_enabled: bool,
    answer_gate: bool,
    matrix: bool,
    secretary: bool,
) -> VoiceEnginePlan {
    let owner = matches!(mode, Some("incoming" | "owner"));
    let prompt = if guest {
        "guest"
    } else if qa {
        "qa"
    } else if prepared && context {
        if incoming {
            "incoming_context"
        } else {
            "outgoing_context"
        }
    } else {
        "default"
    };
    let facts = mode == Some("incoming") && !fast_enabled;
    let fast = prepared && !guest && !qa && (session || owner && fast_enabled);
    let access = fast && owner;
    (
        prompt,
        facts,
        fast,
        access,
        access && !answer_gate && !matrix,
        prepared && !guest && secretary,
    )
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_existing_owner_guest_and_provider_paths() {
        assert_eq!(
            voice_engine_plan(
                Some("incoming"),
                true,
                false,
                false,
                true,
                false,
                false,
                true,
                false,
                false,
                true
            ),
            ("default", false, true, true, true, true)
        );
        assert_eq!(
            voice_engine_plan(
                Some("incoming"),
                true,
                false,
                false,
                true,
                true,
                false,
                true,
                true,
                true,
                true
            ),
            ("incoming_context", false, true, true, false, true)
        );
        assert_eq!(
            voice_engine_plan(
                Some("incoming_guest"),
                true,
                true,
                false,
                true,
                true,
                true,
                true,
                false,
                false,
                true
            ),
            ("guest", false, false, false, false, false)
        );
        assert_eq!(
            voice_engine_plan(
                Some("qa_incoming"),
                true,
                false,
                true,
                true,
                true,
                true,
                true,
                false,
                false,
                true
            ),
            ("qa", false, false, false, false, true)
        );
    }
}
