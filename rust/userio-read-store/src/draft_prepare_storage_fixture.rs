//! Owned, private, test-only in-memory fixture for the existing plain draft
//! prerequisite. Never accepts an externally opened connection.
use super::{response, ObservedDraft, Plan, Refusal};
use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};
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
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|_| Refusal::Unavailable)?;
        let binding: Option<(String, String)> = tx
            .query_row(
                "SELECT account_ref,source FROM conversations WHERE user_id=? AND id=?",
                params![owner, plan.conversation],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
            .map_err(|_| Refusal::Unavailable)?;
        if binding.as_ref().map(|(a, s)| (a.as_str(), s.as_str()))
            != Some((plan.account, plan.channel))
        {
            return Err(Refusal::Unavailable);
        }
        let read = || {
            tx.query_row(
            "SELECT conversation_id,body,status,outbox_receipt,media_ids FROM drafts WHERE user_id=? AND id=?",
            params![owner,plan.id], |r| Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?,
                r.get::<_,String>(2)?,r.get::<_,Option<String>>(3)?,r.get::<_,String>(4)?)))
            .optional().map_err(|_| Refusal::Unavailable)
        };
        if read()?.is_none() {
            if tx.execute("INSERT INTO drafts(user_id,id,conversation_id,body,status,created_at,media_ids) VALUES (?,?,?,?,'proposed',123.0,'[]')",
                params![owner,plan.id,plan.conversation,plan.body]).map_err(|_| Refusal::Unavailable)? != 1 {
                return Err(Refusal::Unavailable);
            }
        }
        let (conversation, body, status, receipt, media) = read()?.ok_or(Refusal::Unavailable)?;
        if serde_json::from_str::<Value>(&media).map_err(|_| Refusal::Unavailable)?
            != serde_json::json!([])
        {
            return Err(Refusal::Invalid("draft_media_conflict"));
        }
        if conversation != plan.conversation || body != plan.body {
            return Err(Refusal::Invalid(
                "Этот запрос уже относится к другому сообщению",
            ));
        }
        // Legacy may return non-sending existing statuses. The outer
        // contract only supports proposed/no receipt; never mutate those.
        if status != "proposed" || receipt.as_deref().is_some_and(|s| !s.is_empty()) {
            return Err(Refusal::Unavailable);
        }
        tx.commit().map_err(|_| Refusal::Unavailable)?;
        response(
            plan,
            &ObservedDraft {
                plan,
                owner,
                id: &plan.id,
                conversation: &conversation,
                body: &body,
                status: &status,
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
