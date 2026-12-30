use super::*;
use serde_json::Value;

fn kind(value: &Value) -> HistoricalKind {
    match value.as_str().unwrap() {
        "direct" => HistoricalKind::Direct,
        "group" => HistoricalKind::Group,
        "channel" => HistoricalKind::Channel,
        "unknown" => HistoricalKind::Unknown,
        "telegram_bot" => HistoricalKind::TelegramBot,
        _ => panic!("unexpected fictional legacy kind"),
    }
}

fn string<'a>(row: &'a Value, key: &str) -> &'a str {
    row[key].as_str().unwrap()
}

#[test]
fn explicit_snapshot_matches_actual_legacy_classification_and_ordered_no_merge_plan() {
    let fixture: Value = serde_json::from_str(include_str!(
        "../tests/fixtures/historical_workspace_identity_plan.json"
    ))
    .unwrap();
    for case in fixture.as_array().unwrap() {
        let rows: Vec<_> = case["rows"]
            .as_array()
            .unwrap()
            .iter()
            .map(|value| ExplicitHistoricalRow {
                owner: string(value, "owner"),
                id: string(value, "id"),
                current_key: string(value, "current_key"),
                source: string(value, "source"),
                account_ref: string(value, "account_ref"),
                peer_id: string(value, "peer_id"),
                sender: string(value, "sender"),
                kind: kind(&value["kind"]),
            })
            .collect();
        let order: Vec<_> = case["observed_telegram_order"]
            .as_array()
            .unwrap()
            .iter()
            .map(|value| value.as_str().unwrap())
            .collect();
        let owner = string(case, "owner");
        let proposals = propose_explicit_metadata(&ExplicitOrderedSnapshot {
            owner,
            rows: &rows,
            observed_telegram_order: &order,
        })
        .unwrap();
        let expected = case["expected"].as_array().unwrap();
        assert_eq!(proposals.len(), rows.len());
        assert_eq!(proposals.len(), expected.len());
        for ((proposal, row), want) in proposals.iter().zip(&rows).zip(expected) {
            assert_eq!(proposal.owner, owner);
            assert_eq!(proposal.id, row.id);
            assert_eq!(proposal.id, string(want, "id"));
            assert_eq!(proposal.original_key, row.current_key);
            assert_eq!(proposal.original_kind, row.kind);
            assert_eq!(
                proposal.proposed_key,
                string(want, "proposed_key"),
                "{}",
                case["name"]
            );
            assert_eq!(
                proposal.proposed_kind,
                kind(&want["proposed_kind"]),
                "{}",
                case["name"]
            );
            assert_eq!(
                proposal.legacy_ambiguity_observed,
                want["legacy_ambiguity_observed"].as_bool().unwrap()
            );
        }
        let proposed_keys: BTreeSet<_> = proposals
            .iter()
            .map(|proposal| proposal.proposed_key.as_str())
            .collect();
        assert_eq!(proposed_keys.len(), rows.len(), "no merged identities");
    }
}

fn telegram_row<'a>(id: &'a str, key: &'a str, peer: &'a str) -> ExplicitHistoricalRow<'a> {
    ExplicitHistoricalRow {
        owner: "fixture-owner",
        id,
        current_key: key,
        source: "telegram",
        account_ref: "fixture-account",
        peer_id: peer,
        sender: "fixture-sender",
        kind: HistoricalKind::Unknown,
    }
}

fn error(rows: &[ExplicitHistoricalRow<'_>], order: &[&str]) -> MetadataPlanError {
    propose_explicit_metadata(&ExplicitOrderedSnapshot {
        owner: "fixture-owner",
        rows,
        observed_telegram_order: order,
    })
    .unwrap_err()
}

#[test]
fn incomplete_or_foreign_metadata_cannot_yield_even_a_proposed_rekey() {
    let valid = telegram_row("fixture-id", "fixture-key", "42");
    let missing_peer = ExplicitHistoricalRow {
        peer_id: "",
        ..valid
    };
    let missing_account = ExplicitHistoricalRow {
        account_ref: "",
        ..valid
    };
    let missing_key = ExplicitHistoricalRow {
        current_key: "",
        ..valid
    };
    assert_eq!(
        error(&[missing_peer], &["fixture-id"]),
        MetadataPlanError::MissingExplicitMetadata
    );
    assert_eq!(
        error(&[missing_account], &["fixture-id"]),
        MetadataPlanError::MissingExplicitMetadata
    );
    assert_eq!(
        error(&[missing_key], &["fixture-id"]),
        MetadataPlanError::MissingExplicitMetadata
    );
    for malformed in [" 42", "42 ", "\u{1c}42", "--42", "4x", "+42", "١٢"] {
        let row = ExplicitHistoricalRow {
            peer_id: malformed,
            ..valid
        };
        assert!(matches!(
            error(&[row], &["fixture-id"]),
            MetadataPlanError::MissingExplicitMetadata | MetadataPlanError::UnsupportedPeer
        ));
    }
    let foreign = ExplicitHistoricalRow {
        owner: "fixture-foreign",
        ..valid
    };
    assert_eq!(
        error(&[foreign], &["fixture-id"]),
        MetadataPlanError::ForeignOwner
    );
    let unknown_whatsapp = ExplicitHistoricalRow {
        source: "whatsapp",
        peer_id: "fixture-peer@g.us",
        sender: "different-fictional-label",
        ..valid
    };
    assert_eq!(
        error(&[unknown_whatsapp], &[]),
        MetadataPlanError::UnverifiedWhatsappSender
    );
}

#[test]
fn exact_candidate_coverage_and_original_occupancy_are_required() {
    let first = telegram_row("fixture-a", "fixture-key-a", "42");
    let second = telegram_row("fixture-b", "fixture-key-b", "43");
    assert_eq!(
        error(&[first, second], &["fixture-a"]),
        MetadataPlanError::CandidateOrderMismatch
    );
    assert_eq!(
        error(&[first, second], &["fixture-a", "fixture-a"]),
        MetadataPlanError::CandidateOrderMismatch
    );
    assert_eq!(
        error(&[first, second], &["fixture-a", "fixture-unknown"]),
        MetadataPlanError::CandidateOrderMismatch
    );
    let nontelegram = ExplicitHistoricalRow {
        source: "sms",
        ..second
    };
    assert_eq!(
        error(&[first, nontelegram], &["fixture-b"]),
        MetadataPlanError::CandidateOrderMismatch
    );
    assert_eq!(
        error(
            &[
                first,
                ExplicitHistoricalRow {
                    id: first.id,
                    ..second
                }
            ],
            &["fixture-a", "fixture-a"]
        ),
        MetadataPlanError::DuplicateIdentity
    );
    assert_eq!(
        error(
            &[
                first,
                ExplicitHistoricalRow {
                    current_key: first.current_key,
                    ..second
                }
            ],
            &["fixture-a", "fixture-b"]
        ),
        MetadataPlanError::DuplicateIdentity
    );
}
