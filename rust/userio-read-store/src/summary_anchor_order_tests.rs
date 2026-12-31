use super::*;
use serde::Deserialize;

#[derive(Deserialize)]
struct Row {
    owner: String,
    conversation_id: String,
    message_id: String,
    source: String,
    rowid: i64,
    received_at: f64,
    deleted_at: Option<f64>,
}
impl Row {
    fn metadata(&self) -> MessageAnchorMetadata<'_> {
        MessageAnchorMetadata {
            owner: &self.owner,
            conversation_id: &self.conversation_id,
            message_id: &self.message_id,
            source: &self.source,
            rowid: self.rowid,
            received_at: self.received_at,
            deleted_at: self.deleted_at,
        }
    }
}
#[derive(Deserialize)]
struct Case {
    message_id: String,
    source: String,
    rowid: Option<i64>,
    frontier: i64,
    anchor: Option<i64>,
    order: String,
}
#[derive(Deserialize)]
struct Fixture {
    rows: Vec<Row>,
    cases: Vec<Case>,
}
fn fixture() -> Fixture {
    serde_json::from_str(include_str!("../tests/fixtures/summary_anchor_order.json")).unwrap()
}
fn conversation() -> ConversationIdentity {
    ConversationIdentity {
        id: "chat".into(),
        source: "toy-a".into(),
        account_ref: "fixture-account".into(),
        peer_id: "fixture-peer".into(),
    }
}

#[test]
fn shared_legacy_anchor_and_frontier_cases() {
    let f = fixture();
    let owner = AdmittedOwner::from_admission("fictional-a").unwrap();
    let conversation = conversation();
    let rows: Vec<_> = f
        .rows
        .iter()
        .filter(|r| r.owner == "fictional-a" && r.conversation_id == "chat")
        .map(Row::metadata)
        .collect();
    for case in f.cases {
        let request = AnchorRequest {
            message_id: &case.message_id,
            source: &case.source,
            rowid: case.rowid,
        };
        assert_eq!(
            resolve_message_anchor(&owner, &conversation, request, &rows).unwrap(),
            case.anchor
        );
        let expected = match case.order.as_str() {
            "unrequested" => SummaryAnchorOrdering::Unrequested,
            "unresolved" => SummaryAnchorOrdering::Unresolved,
            "conflict" => SummaryAnchorOrdering::ConflictingArrivalFrontier {
                anchor_rowid: case.anchor.unwrap(),
            },
            "clear" => SummaryAnchorOrdering::NoOrderingConflict {
                anchor_rowid: case.anchor.unwrap(),
            },
            _ => panic!("invalid fixture"),
        };
        assert_eq!(
            summary_anchor_ordering(&owner, &conversation, request, case.frontier, &rows).unwrap(),
            expected
        );
    }
}

#[test]
fn foreign_or_duplicate_snapshot_refused_without_selecting() {
    let f = fixture();
    let owner = AdmittedOwner::from_admission("fictional-a").unwrap();
    let conversation = conversation();
    let request = AnchorRequest {
        message_id: "shared",
        source: "toy-a",
        rowid: None,
    };
    for rows in [
        vec![f.rows[0].metadata(), f.rows[5].metadata()],
        vec![f.rows[0].metadata(), f.rows[6].metadata()],
        vec![f.rows[0].metadata(), f.rows[0].metadata()],
    ] {
        assert_eq!(
            resolve_message_anchor(&owner, &conversation, request, &rows),
            Err(AnchorMetadataError::IncoherentFacts)
        );
        assert_eq!(
            summary_anchor_ordering(&owner, &conversation, request, 14, &rows),
            Err(AnchorMetadataError::IncoherentFacts)
        );
    }
}

#[test]
fn rowid_syntax_and_sqlite_range_do_not_wrap() {
    for (raw, wanted) in [
        (" +١_٠ ", 10),
        ("-9223372036854775808", i64::MIN),
        ("9223372036854775807", i64::MAX),
    ] {
        assert_eq!(parse_rowid(raw).unwrap(), Some(wanted));
    }
    for raw in ["_1", "1__2", "1_", "", "１２x"] {
        assert_eq!(parse_rowid(raw).unwrap(), None);
    }
    assert_eq!(
        parse_rowid("9223372036854775808"),
        Err(AnchorMetadataError::RowidOutOfRange)
    );
    assert_eq!(
        parse_rowid("-9223372036854775809"),
        Err(AnchorMetadataError::RowidOutOfRange)
    );
}
