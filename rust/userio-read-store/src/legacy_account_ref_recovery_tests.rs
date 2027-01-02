use super::*;

fn account<'a>(
    owner_id: &'a str,
    id: &'a str,
    provider: &'a str,
    enabled: i64,
) -> LegacyAccountFacts<'a> {
    LegacyAccountFacts {
        owner_id,
        id,
        provider,
        enabled,
    }
}

fn choose<'a>(
    source: &'a str,
    current: &'a str,
    accounts: &[LegacyAccountFacts<'a>],
) -> RecoveryDecision<'a> {
    propose_legacy_account_ref(
        &LegacyConversationFacts {
            owner_id: "fictional-owner",
            conversation_id: "fictional-conversation",
            source,
            account_ref: current,
        },
        accounts,
    )
}
fn proposed(decision: RecoveryDecision<'_>, expected: &str) {
    let RecoveryDecision::Proposed(proposal) = decision else {
        panic!("expected uncommittable proposal")
    };
    assert_eq!(proposal.owner_id, "fictional-owner");
    assert_eq!(proposal.conversation_id, "fictional-conversation");
    assert_eq!(proposal.expected_account_ref, "");
    assert_eq!(proposal.proposed_account_ref, expected);
    assert!(matches!(
        proposal.blocked,
        RecoveryBlocker::MissingVerifiedWriterOwner
    ));
}

#[test]
fn exact_namespaced_and_generic_chatgpt_legacy_distinction() {
    let accounts = [
        account("fictional-owner", "chatgpt:fixture", "chatgpt", 0),
        account("fictional-owner", "generic", "chatgpt", 1),
        account("fictional-owner", "not-one", "chatgpt", 2),
        account("foreign-fictional-owner", "chatgpt:fixture", "chatgpt", 1),
    ];
    proposed(choose("chatgpt:fixture", "", &accounts), "chatgpt:fixture");
    proposed(choose("chatgpt", "", &accounts), "generic");
    assert!(matches!(
        choose("chatgpt:not-found", "", &accounts),
        RecoveryDecision::LeaveUnbound
    ));
    assert!(matches!(
        choose("ChatGPT", "", &accounts),
        RecoveryDecision::LeaveUnbound
    ));
    assert!(matches!(
        choose("chatgpt", "already", &accounts),
        RecoveryDecision::AlreadyBound
    ));
}

#[test]
fn sms_preference_is_enabled_and_owner_scoped() {
    let mut accounts = [
        account("fictional-owner", "sms", "sms", 1),
        account("fictional-owner", "other", "sms", 1),
        account("foreign-fictional-owner", "sms", "sms", 1),
        account("fictional-owner", "wrong-provider", "chatgpt", 1),
    ];
    proposed(choose("sms", "", &accounts), "sms");
    accounts[0].enabled = 0;
    proposed(choose("sms", "", &accounts), "other");
    accounts[1].enabled = 0;
    assert!(matches!(
        choose("sms", "", &accounts),
        RecoveryDecision::LeaveUnbound
    ));
}

#[test]
fn ambiguity_and_unsupported_source_never_guess() {
    let accounts = [
        account("fictional-owner", "one", "chatgpt", 1),
        account("fictional-owner", "two", "chatgpt", 1),
        account("fictional-owner", "sms-1", "sms", 1),
        account("fictional-owner", "sms-2", "sms", 1),
        account("foreign-fictional-owner", "sms", "sms", 1),
    ];
    assert!(matches!(
        choose("chatgpt", "", &accounts),
        RecoveryDecision::LeaveUnbound
    ));
    assert!(matches!(
        choose("sms", "", &accounts),
        RecoveryDecision::LeaveUnbound
    ));
    assert!(matches!(
        choose("telegram", "", &accounts),
        RecoveryDecision::LeaveUnbound
    ));
    let duplicates = [
        account("fictional-owner", "sms", "sms", 1),
        account("fictional-owner", "sms", "sms", 1),
    ];
    assert!(matches!(
        choose("sms", "", &duplicates),
        RecoveryDecision::LeaveUnbound
    ));
    let foreign = [account(
        "foreign-fictional-owner",
        "chatgpt:fixture",
        "chatgpt",
        1,
    )];
    assert!(matches!(
        choose("chatgpt:fixture", "", &foreign),
        RecoveryDecision::LeaveUnbound
    ));
    let invalid = LegacyConversationFacts {
        owner_id: "",
        conversation_id: "fictional-conversation",
        source: "sms",
        account_ref: "",
    };
    assert!(matches!(
        propose_legacy_account_ref(&invalid, &accounts),
        RecoveryDecision::InvalidIdentityFacts
    ));
}
