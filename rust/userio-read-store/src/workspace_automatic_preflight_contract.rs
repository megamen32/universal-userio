//! Exact pure ordering of the existing automatic_event_check decision.
//! No policy calculation, request admission, model, or side effect.
#[derive(Clone, Copy)]
pub(crate) struct AutomaticEventFacts<'a> {
    pub(crate) paused: bool,
    pub(crate) sender_is_bot: bool,
    pub(crate) source: &'a str,
    pub(crate) peer: &'a str,
    pub(crate) deleted: bool,
    pub(crate) already_read: bool,
    pub(crate) policy_allowed: bool,
}

/// Legacy checks the current reply only after the prior stop reasons.
/// An unreadable reply observation remains an error, never a needed event.
pub(crate) fn automatic_preflight_reason<E>(
    facts: AutomaticEventFacts<'_>,
    owner_already_replied: impl FnOnce() -> Result<bool, E>,
) -> Result<&'static str, E> {
    if facts.paused {
        return Ok("automatic_ai_paused");
    }
    const AUTOMATED_PEERS: [&str; 4] = ["8810909089", "8612415098", "8619283086", "8910872784"];
    if facts.sender_is_bot
        || facts.source.split(':').next() == Some("chatgpt")
        || (facts.source == "telegram" && AUTOMATED_PEERS.contains(&facts.peer))
    {
        return Ok("automated_source");
    }
    if facts.deleted {
        return Ok("source_deleted");
    }
    if facts.already_read {
        return Ok("already_read");
    }
    if owner_already_replied()? {
        return Ok("owner_already_replied");
    }
    if !facts.policy_allowed {
        return Ok("workspace_policy_denied");
    }
    Ok("")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn base() -> AutomaticEventFacts<'static> {
        AutomaticEventFacts {
            paused: false,
            sender_is_bot: false,
            source: "telegram",
            peer: "normal",
            deleted: false,
            already_read: false,
            policy_allowed: true,
        }
    }

    #[test]
    fn legacy_exact_reason_priority_and_lazy_reply_check() {
        for (facts, expected) in [
            (
                AutomaticEventFacts {
                    paused: true,
                    sender_is_bot: true,
                    deleted: true,
                    already_read: true,
                    policy_allowed: false,
                    ..base()
                },
                "automatic_ai_paused",
            ),
            (
                AutomaticEventFacts {
                    source: "chatgpt:fixture",
                    deleted: true,
                    ..base()
                },
                "automated_source",
            ),
            (
                AutomaticEventFacts {
                    source: "telegram",
                    peer: "8810909089",
                    deleted: true,
                    ..base()
                },
                "automated_source",
            ),
            (
                AutomaticEventFacts {
                    sender_is_bot: true,
                    already_read: true,
                    ..base()
                },
                "automated_source",
            ),
            (
                AutomaticEventFacts {
                    deleted: true,
                    already_read: true,
                    ..base()
                },
                "source_deleted",
            ),
            (
                AutomaticEventFacts {
                    already_read: true,
                    policy_allowed: false,
                    ..base()
                },
                "already_read",
            ),
        ] {
            let result: Result<_, ()> =
                automatic_preflight_reason(facts, || panic!("reply read must be skipped"));
            assert_eq!(result, Ok(expected));
        }
        let denied = AutomaticEventFacts {
            policy_allowed: false,
            ..base()
        };
        assert_eq!(
            automatic_preflight_reason(denied, || Ok::<_, ()>(true)),
            Ok("owner_already_replied")
        );
        assert_eq!(
            automatic_preflight_reason(denied, || Ok::<_, ()>(false)),
            Ok("workspace_policy_denied")
        );
        assert_eq!(
            automatic_preflight_reason(base(), || Ok::<_, ()>(false)),
            Ok("")
        );
        // Telegram automation peer matching is exact, not an account alias.
        let alias = AutomaticEventFacts {
            source: "telegram:fixture",
            peer: "8810909089",
            ..base()
        };
        assert_eq!(
            automatic_preflight_reason(alias, || Ok::<_, ()>(false)),
            Ok("")
        );
        assert_eq!(
            automatic_preflight_reason(base(), || Err("unknown reply")),
            Err("unknown reply")
        );
    }
}
