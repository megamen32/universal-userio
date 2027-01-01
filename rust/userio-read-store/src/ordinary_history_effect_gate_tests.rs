use super::super::AdmittedOrdinaryHistory;
use super::super::CurrentOrdinaryExpiry;
use super::*;
use crate::{
    pending_draft_list::CompletedPendingDraftExpiry, workspace_chat_policy::ReadCapabilityFact,
    AdmittedOwner, ReadStore,
};

fn fixture() -> ReadStore {
    super::super::super::tests::fixture_with_extra(concat!(
        include_str!("../tests/fixtures/ordinary_history_completion.sql"),
        include_str!("../tests/fixtures/ordinary_history_effect_gate.sql")
    ))
}

fn selected<'s, 'f, 'a, 'r>(
    store: &'s ReadStore,
    admitted: &'f AdmittedOrdinaryHistory<'a, 'r>,
    expiry_store: &'a ReadStore,
) -> Gate<'s, 'f, 'a, 'r> {
    store
        .complete_ordinary_history(
            admitted,
            Some(CurrentOrdinaryExpiry {
                request: admitted,
                completed: CompletedPendingDraftExpiry::for_synthetic_fixture(
                    admitted.owner,
                    expiry_store,
                ),
            }),
        )
        .unwrap()
}

fn messages<'g>(gate: &'g Gate<'_, '_, '_, '_>) -> &'g [Value] {
    let Gate::Partial { messages, .. } = gate else {
        panic!("expected pending gate")
    };
    messages
}

fn edit<'g, 's, 'f, 'a, 'r>(
    gate: &'g Gate<'s, 'f, 'a, 'r>,
    allowed: bool,
) -> EditReceipt<'g, 's, 'f, 'a, 'r> {
    EditReceipt { gate, allowed }
}

fn audio<'g, 's, 'f, 'a, 'r>(
    gate: &'g Gate<'s, 'f, 'a, 'r>,
    present: bool,
) -> AudioReceipt<'g, 's, 'f, 'a, 'r> {
    let Gate::Partial {
        header,
        messages,
        binding,
        ..
    } = gate
    else {
        panic!("expected pending gate")
    };
    let scope = OwnedAudioScope {
        owner: binding.request.owner.user_id(),
        conversation_id: header["id"].as_str().unwrap(),
        source: header["source"].as_str().unwrap(),
        account_ref: header["account_ref"].as_str().unwrap(),
        peer_ref: header["peer_id"].as_str().unwrap(),
    };
    AudioReceipt {
        gate,
        observations: messages
            .iter()
            .filter(|m| eligible_message(scope.source, m))
            .map(|message| {
                let metadata = (present && message["message_id"] == "fixture-call").then(|| {
                    VerifiedAudioMetadata {
                        scope,
                        message_id: message["message_id"].as_str().unwrap(),
                        sender: message["sender"].as_str().unwrap(),
                        manifest_complete: true,
                        sample_rate: 8000,
                        caller_frames: 8000,
                        assistant_frames: 8000,
                        caller_transcript: "Fictional caller",
                        assistant_transcript: "Fictional assistant",
                    }
                });
                AudioObservation { message, metadata }
            })
            .collect(),
    }
}

#[test]
fn observed_effects_only_match_actual_legacy_fields_and_order() {
    let store = fixture();
    let owner = AdmittedOwner::from_admission("owner-a").unwrap();
    let admitted = AdmittedOrdinaryHistory {
        owner: &owner,
        read: ReadCapabilityFact::Enabled,
        raw_conversation_id: "history-alias",
    };
    let gate = selected(&store, &admitted, &store);
    let initial = messages(&gate).to_vec();
    let parts: Vec<Value> = [
        include_str!("../tests/fixtures/ordinary_history_effect_gate_a.json"),
        include_str!("../tests/fixtures/ordinary_history_effect_gate_b.json"),
    ]
    .into_iter()
    .map(|text| serde_json::from_str(text).unwrap())
    .collect();
    for case in parts.iter().flat_map(|part| part.as_array().unwrap()) {
        let result = gate
            .resolve_effects(
                Some(edit(&gate, case["allowed"].as_bool().unwrap())),
                Some(audio(&gate, case["audio_present"].as_bool().unwrap())),
            )
            .unwrap();
        match result {
            GateResolution::Shaped(body) => {
                assert_eq!(body["messages"], case["messages"]);
                assert_eq!(body["id"], "tg%2Fdetail");
                assert_eq!(body["drafts"].as_array().unwrap().len(), 2);
            }
            other => panic!("expected shaped synthetic body {other:?}"),
        }
    }
    assert_eq!(messages(&gate), initial);
    let none = gate.resolve_effects(None, None).unwrap();
    assert_eq!(
        none,
        GateResolution::Pending {
            messages: initial.clone(),
            missing: vec![
                MissingEnrichment::TelegramEditCapability,
                MissingEnrichment::CallAudio,
            ]
        }
    );
    let only_edit = gate
        .resolve_effects(Some(edit(&gate, false)), None)
        .unwrap();
    assert!(
        matches!(only_edit,GateResolution::Pending {messages, missing}
        if missing == vec![MissingEnrichment::CallAudio]
        && messages.iter().all(|m| m["can_edit"] == false && m.get("call_audio").is_none()))
    );
    let only_audio = gate
        .resolve_effects(None, Some(audio(&gate, true)))
        .unwrap();
    assert!(
        matches!(only_audio,GateResolution::Pending {messages, missing}
        if missing == vec![MissingEnrichment::TelegramEditCapability]
        && messages.iter().all(|m| m.get("can_edit").is_none()))
    );
}

#[test]
fn exact_gate_and_message_coverage_refuse_mismatched_receipts() {
    let store = fixture();
    let foreign_store = fixture();
    let owner = AdmittedOwner::from_admission("owner-a").unwrap();
    let another_owner = AdmittedOwner::from_admission("owner-a").unwrap();
    let admitted = AdmittedOrdinaryHistory {
        owner: &owner,
        read: ReadCapabilityFact::Enabled,
        raw_conversation_id: "history-alias",
    };
    let same_text_request = AdmittedOrdinaryHistory {
        owner: &owner,
        read: ReadCapabilityFact::Enabled,
        raw_conversation_id: "history-alias",
    };
    let foreign_owner_request = AdmittedOrdinaryHistory {
        owner: &another_owner,
        read: ReadCapabilityFact::Enabled,
        raw_conversation_id: "history-alias",
    };
    let different_owner = AdmittedOwner::from_admission("owner-b").unwrap();
    let different_owner_request = AdmittedOrdinaryHistory {
        owner: &different_owner,
        read: ReadCapabilityFact::Enabled,
        raw_conversation_id: "tg%2Fdetail",
    };
    let gate = selected(&store, &admitted, &store);
    for other in [
        selected(&foreign_store, &admitted, &foreign_store),
        selected(&store, &same_text_request, &store),
        selected(&store, &foreign_owner_request, &store),
        selected(&store, &different_owner_request, &store),
        selected(&store, &admitted, &store),
    ] {
        assert_eq!(
            gate.resolve_effects(Some(edit(&other, true)), None),
            Err(GateError::WrongReceiptScope)
        );
        assert_eq!(
            gate.resolve_effects(None, Some(audio(&other, false))),
            Err(GateError::WrongReceiptScope)
        );
    }
    let mut reversed = audio(&gate, false);
    reversed.observations.reverse();
    assert_eq!(
        gate.resolve_effects(None, Some(reversed)),
        Err(GateError::WrongMessageCoverage)
    );
    let mut missing = audio(&gate, false);
    missing.observations.pop();
    assert_eq!(
        gate.resolve_effects(None, Some(missing)),
        Err(GateError::WrongMessageCoverage)
    );
    let mut wrong_message = audio(&gate, false);
    wrong_message.observations[0].message = &messages(&gate)[0];
    assert_eq!(
        gate.resolve_effects(None, Some(wrong_message)),
        Err(GateError::WrongMessageCoverage)
    );
    let mut wrong_scope = audio(&gate, true);
    wrong_scope.observations[0]
        .metadata
        .as_mut()
        .unwrap()
        .scope
        .owner = "foreign";
    assert_eq!(
        gate.resolve_effects(None, Some(wrong_scope)),
        Err(GateError::InvalidAudio)
    );
}

#[test]
fn matrix_observed_absent_audio_omits_field_without_telegram_edit() {
    let store = fixture();
    let owner = AdmittedOwner::from_admission("owner-a").unwrap();
    let admitted = AdmittedOrdinaryHistory {
        owner: &owner,
        read: ReadCapabilityFact::Enabled,
        raw_conversation_id: "matrix-audio",
    };
    let gate = selected(&store, &admitted, &store);
    assert_eq!(
        gate.resolve_effects(Some(edit(&gate, false)), None),
        Err(GateError::UnexpectedReceipt)
    );
    let observed = gate
        .resolve_effects(None, Some(audio(&gate, false)))
        .unwrap();
    let GateResolution::Shaped(body) = observed else {
        panic!("expected shaped Matrix body")
    };
    assert_eq!(body["id"], "matrix-audio");
    assert_eq!(body["messages"], json!(messages(&gate)));
    assert!(body["messages"][0].get("can_edit").is_none());
    assert!(body["messages"][0].get("call_audio").is_none());
}
