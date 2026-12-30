//! Owned, private, test-only in-memory fixture for the existing plain draft
//! prerequisite. Never accepts an externally opened connection.
use super::{response, ObservedDraft, Plan, Refusal};
use crate::draft_prepare_store::{prepare_text_draft, PrepareTextError};
use rusqlite::{params, Connection};
use serde_json::Value;

struct Fixture {
    db: Connection,
}
impl Fixture {
    fn new() -> rusqlite::Result<Self> {
        let db = Connection::open_in_memory()?;
        db.execute_batch(include_str!("../tests/fixtures/draft_prepare_storage.sql"))?;
        Ok(Self { db })
    }

    fn observe(&mut self, plan: &Plan<'_>) -> Result<(u16, Value), Refusal> {
        let owner = plan.request.owner.user_id();
        // This fixture cannot use arbitrary users or actual provider routes.
        if (owner, plan.conversation, plan.account, plan.channel)
            != (
                "fictional-owner",
                "fixture-chat",
                "fixture-account",
                "fixture",
            )
        {
            return Err(Refusal::Unavailable);
        }
        let prepared = prepare_text_draft(
            &mut self.db,
            plan.request.owner,
            &plan.id,
            plan.conversation,
            plan.account,
            plan.channel,
            &plan.body,
            123.0,
        )
        .map_err(|error| match error {
            PrepareTextError::MediaConflict => Refusal::Invalid("draft_media_conflict"),
            PrepareTextError::RequestConflict => {
                Refusal::Invalid("Этот запрос уже относится к другому сообщению")
            }
            _ => Refusal::Unavailable,
        })?;
        // Keep the existing narrowed HTTP fixture response policy separate
        // from the store: non-proposed legacy statuses are observed but
        // never converted to an approval-capable prepare response here.
        if prepared.status != "proposed" || !prepared.receipt.is_empty() {
            return Err(Refusal::Unavailable);
        }
        response(
            plan,
            &ObservedDraft {
                plan,
                owner,
                id: &plan.id,
                conversation: plan.conversation,
                body: &plan.body,
                status: &prepared.status,
                committed: true,
                empty_attachments_entities_receipt: true,
            },
        )
    }
}

#[test]
fn retry_collision_foreign_and_commit_failure() {
    use super::{prepare, ConversationObservation, VerifiedPrepare};
    use crate::AdmittedOwner;
    use serde_json::json;
    let owner = AdmittedOwner::from_admission("fictional-owner").unwrap();
    let body =
        json!({"conversation_id":"alias","text":"fictional text","request_id":"fictional-request"});
    let request = VerifiedPrepare {
        owner: &owner,
        method: "POST",
        path: "/v1/messages/prepare",
        send_enabled: true,
        unrestricted: true,
        body: &body,
    };
    let obs = ConversationObservation {
        request: &request,
        raw_id: "alias",
        canonical_id: "fixture-chat",
        account: "fixture-account",
        channel: "fixture",
        enabled: true,
        reply_capable: true,
    };
    let plan = prepare(&request, Some(&obs)).unwrap();
    let mut fixture = Fixture::new().unwrap();
    fixture.db.execute("INSERT INTO drafts(user_id,id,conversation_id,body,status,created_at) VALUES ('foreign',?,'other','foreign body','approved',1)",params![plan.id]).unwrap();
    let first = fixture.observe(&plan).unwrap();
    assert_eq!(fixture.observe(&plan), Ok(first));
    let owners: i64 = fixture
        .db
        .query_row("SELECT count(*) FROM drafts", [], |row| row.get(0))
        .unwrap();
    assert_eq!(owners, 2);
    fixture
        .db
        .execute(
            "UPDATE drafts SET body='original' WHERE user_id='fictional-owner'",
            [],
        )
        .unwrap();
    assert!(matches!(fixture.observe(&plan), Err(Refusal::Invalid(_))));
    assert_eq!(
        fixture
            .db
            .query_row(
                "SELECT body FROM drafts WHERE user_id='fictional-owner'",
                [],
                |r| r.get::<_, String>(0)
            )
            .unwrap(),
        "original"
    );
    fixture.db.execute("UPDATE drafts SET body='fictional text',status='approved' WHERE user_id='fictional-owner'",[]).unwrap();
    assert_eq!(fixture.observe(&plan), Err(Refusal::Unavailable));
    assert_eq!(
        fixture
            .db
            .query_row("SELECT body FROM drafts WHERE user_id='foreign'", [], |r| r
                .get::<_, String>(0))
            .unwrap(),
        "foreign body"
    );
    let mut failing = Fixture::new().unwrap();
    failing.db.execute_batch("CREATE TABLE parent(id INTEGER PRIMARY KEY); CREATE TABLE deferred(child INTEGER REFERENCES parent(id) DEFERRABLE INITIALLY DEFERRED); CREATE TRIGGER fail_commit AFTER INSERT ON drafts BEGIN INSERT INTO deferred VALUES (1); END;").unwrap();
    assert_eq!(failing.observe(&plan), Err(Refusal::Unavailable));
    assert_eq!(
        failing
            .db
            .query_row("SELECT count(*) FROM drafts", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        0
    );
}
