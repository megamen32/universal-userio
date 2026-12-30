//! Test-only owned memory source for MAX task-reply association. Separate
//! from Telegram poll/message admission. A historical receipt is read, not
//! generated; never creates a task/operation, sends, or grants authority.
use crate::AdmittedOwner;
use rusqlite::{params, Connection, OptionalExtension, Row};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;

struct VerifiedMaxRead<'a> {
    owner: &'a AdmittedOwner<'a>,
    tool: &'a str,
    source: &'a str,
    account: &'a str,
    conversation: &'a str,
    peer: &'a str,
    message: &'a str,
    timestamp: f64,
    read_allowed: bool,
    ignored: bool,
}
#[derive(Debug, PartialEq)]
enum Unavailable {
    Refused,
    Storage,
}
fn db<T>(r: rusqlite::Result<T>) -> Result<T, Unavailable> {
    r.map_err(|_| Unavailable::Storage)
}
fn outcome(status: &str, reason: &str) -> Value {
    json!({"status":status,"reason":reason})
}
// Legacy task_reply_association._nonempty uses CPython str.strip,
// which includes these four C0 separators outside Unicode White_Space.
fn nonempty(value: &str) -> bool {
    !value
        .trim_matches(|c: char| c.is_whitespace() || matches!(c, '\u{001c}'..='\u{001f}'))
        .is_empty()
}
#[derive(Clone, Debug, PartialEq)]
struct Scope {
    task: String,
    actor: String,
    project: String,
    version: i64,
    provider: String,
    account: String,
    conversation: String,
    contact: String,
    namespace: String,
    source: String,
}
impl Scope {
    fn row(r: &Row<'_>) -> rusqlite::Result<Self> {
        Ok(Self {
            task: r.get("task_id")?,
            actor: r.get("actor_id")?,
            project: r.get("project_id")?,
            version: r.get("mandate_version")?,
            provider: r.get::<_, String>("channel")?.to_lowercase(),
            account: r.get("account_ref")?,
            conversation: r.get("conversation_id")?,
            contact: r.get("catalog_contact_id")?,
            namespace: r.get("catalog_namespace")?,
            source: r.get("catalog_record_id")?,
        })
    }
}
#[derive(Clone, Debug, PartialEq)]
struct Receipt {
    op: String,
    scope: Scope,
}
fn sha(s: &str) -> String {
    format!("{:x}", Sha256::digest(s.as_bytes()))
}
fn canonical_supported(v: &Value) -> bool {
    match v {
        Value::Number(n) => n.is_i64() || n.is_u64(),
        Value::Array(a) => a.iter().all(canonical_supported),
        Value::Object(o) => o.values().all(canonical_supported),
        _ => true,
    }
}
fn receipt(
    tx: &Connection,
    f: &VerifiedMaxRead<'_>,
    reply: &str,
    r: &Row<'_>,
) -> Result<Option<Receipt>, Unavailable> {
    let s = Scope {
        task: db(r.get("task_id"))?,
        actor: db(r.get("actor_id"))?,
        project: db(r.get("project_id"))?,
        version: db(r.get("mandate_version"))?,
        provider: "max".to_string(),
        account: db(r.get("account_ref"))?,
        conversation: f.conversation.to_string(),
        contact: db(r.get("catalog_contact_id"))?,
        namespace: db(r.get("catalog_namespace"))?,
        source: db(r.get("catalog_record_id"))?,
    };
    let op_raw: String = db(r.get("operation_json"))?;
    let Ok(operation) = serde_json::from_str::<Value>(&op_raw) else {
        return Ok(None);
    };
    if !operation.is_object() {
        return Ok(None);
    }
    if !canonical_supported(&operation) {
        return Err(Unavailable::Refused);
    }
    // Python persisted operation JSON is sorted compact UTF-8. Refuse
    // unsupported encodings rather than hashing differently.
    let encoded = serde_json::to_string(&operation).map_err(|_| Unavailable::Refused)?;
    if encoded != op_raw {
        return Err(Unavailable::Refused);
    }
    let hash: String = db(r.get("operation_hash"))?;
    let claim_hash: String = db(r.get("claim_hash"))?;
    let status: String = db(r.get("operation_status"))?;
    let body: String = db(r.get("body"))?;
    let expected = json!({"task_id":s.task,"actor_id":s.actor,"account_ref":s.account,
        "channel":"max","conversation_id":f.conversation,"recipient_id":db(r.get::<_,String>("peer_id"))?,
        "qualification_id":db(r.get::<_,String>("qualification_id"))?,
        "catalog_binding_hash":db(r.get::<_,String>("binding_hash"))?,"mandate_version":s.version,
        "content_sha256":sha(&body)});
    if sha(&encoded) != hash
        || status != "reserved"
        || claim_hash != hash
        || expected
            .as_object()
            .unwrap()
            .iter()
            .any(|(k, v)| operation.get(k) != Some(v))
        || db(r.get::<_, String>("qualification_account_ref"))? != f.account
        || db(r.get::<_, String>("qualification_provider"))?.to_lowercase() != "max"
        || db(r.get::<_, String>("qualification_conversation_id"))? != f.conversation
        || db(r.get::<_, String>("conversation_provider"))?.to_lowercase() != "max"
        || db(r.get::<_, String>("conversation_account_ref"))? != f.account
    {
        return Ok(None);
    }
    let peer: String = db(r.get("conversation_peer_id"))?;
    if peer != f.peer {
        return Err(Unavailable::Refused);
    }
    let key = if f.account.starts_with("max:") {
        format!("{}|{}:{}", f.account, peer, reply)
    } else {
        format!("max-{}-{}", peer, reply)
    };
    let sent:Option<(String,String,String)>=db(tx.query_row(
        "SELECT direction,conversation_id,body FROM messages WHERE user_id=? AND source='max' AND message_id=? AND deleted_at IS NULL",
        params![f.owner.user_id(),key],|v|Ok((v.get(0)?,v.get(1)?,v.get(2)?))).optional())?;
    // Legacy Store.message truncates at 65536 characters.
    if !sent.is_some_and(|(direction, conversation, stored)| {
        direction == "outgoing"
            && conversation == f.conversation
            && stored.chars().take(65_536).collect::<String>() == body
    }) {
        return Ok(None);
    }
    Ok(Some(Receipt {
        op: db(r.get("operation_id"))?,
        scope: s,
    }))
}

fn read(tx: &Connection, f: &VerifiedMaxRead<'_>) -> Result<Option<Value>, Unavailable> {
    if f.tool != "userio.channels.read"
        || f.source != "max"
        || !f.read_allowed
        || f.ignored
        || !f.timestamp.is_finite()
        || [f.account, f.conversation, f.peer, f.message]
            .iter()
            .any(|v| !nonempty(v))
        || !(f.account == "max" || f.account.starts_with("max:"))
    {
        return Err(Unavailable::Refused);
    }
    let current: Option<(String, String, f64)> = db(tx
        .query_row(
            "SELECT m.direction,m.provider_reply_to,m.received_at FROM messages m
         JOIN conversations c ON c.user_id=m.user_id AND c.id=m.conversation_id
         WHERE m.user_id=? AND m.source='max' AND m.message_id=? AND m.conversation_id=?
         AND c.source='max' AND c.account_ref=? AND c.peer_id=? AND m.deleted_at IS NULL",
            params![
                f.owner.user_id(),
                f.message,
                f.conversation,
                f.account,
                f.peer
            ],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional())?;
    let Some((direction, reply, at)) = current else {
        return Err(Unavailable::Refused);
    };
    if at != f.timestamp {
        return Err(Unavailable::Refused);
    }
    if direction != "incoming" || !nonempty(&reply) {
        return Ok(None);
    }
    let mut scope_stmt =
        db(tx.prepare(include_str!("../tests/fixtures/max_task_scope_query.sql")))?;
    let scopes = db(scope_stmt.query_map(
        params![f.owner.user_id(), f.conversation, f.account, "max"],
        Scope::row,
    ))?;
    let scopes = db(scopes.collect::<rusqlite::Result<Vec<_>>>())?;
    let mut receipt_by_operation = BTreeMap::<String, Receipt>::new();
    if reply.bytes().all(|b| b.is_ascii_digit()) {
        let mut stmt =
            db(tx.prepare(include_str!("../tests/fixtures/max_task_receipt_query.sql")))?;
        let mut rows =
            db(stmt.query(params![f.owner.user_id(), f.conversation, reply, f.account]))?;
        while let Some(row) = db(rows.next())? {
            if let Some(receipt) = receipt(tx, f, &reply, row)? {
                if receipt_by_operation
                    .get(&receipt.op)
                    .is_some_and(|old| old != &receipt)
                {
                    return Ok(Some(outcome("denied", "operation_receipt_conflict")));
                }
                receipt_by_operation.insert(receipt.op.clone(), receipt);
            }
        }
    }
    if receipt_by_operation.is_empty() {
        return Ok(Some(if scopes.is_empty() {
            outcome("denied", "orphan_reply_target")
        } else {
            outcome("unresolved", "no_exact_replied_to_operation")
        }));
    }
    if receipt_by_operation.len() != 1 {
        return Ok(Some(outcome(
            "unresolved",
            "multiple_exact_operation_receipts",
        )));
    }
    let receipt = receipt_by_operation.into_values().next().unwrap();
    let s = &receipt.scope;
    if [
        receipt.op.as_str(),
        &s.task,
        &s.actor,
        &s.project,
        &s.contact,
        &s.source,
    ]
    .iter()
    .any(|v| !nonempty(v))
        || s.version < 1
    {
        return Ok(Some(outcome("denied", "operation_receipt_scope_invalid")));
    }
    let mut matching = scopes.iter().filter(|v| v.task == s.task);
    let Some(scope) = matching.next() else {
        return Ok(Some(outcome("denied", "task_source_scope_not_found")));
    };
    if matching.next().is_some() {
        return Ok(Some(outcome("unresolved", "task_source_scope_ambiguous")));
    }
    if scope.actor != s.actor
        || scope.project != s.project
        || scope.version != s.version
        || scope.provider != s.provider
        || scope.account != s.account
        || scope.conversation != s.conversation
    {
        return Ok(Some(outcome("denied", "operation_scope_mismatch")));
    }
    if (!scope.contact.is_empty() && scope.contact != s.contact)
        || (!scope.namespace.is_empty() && scope.namespace != s.namespace)
        || (!scope.source.is_empty() && scope.source != s.source)
    {
        return Ok(Some(outcome("denied", "operation_source_scope_mismatch")));
    }
    Ok(Some(
        json!({"status":"linked","reason":"exact_replied_to_operation","task_id":s.task,"operation_id":receipt.op,
        "contact_id":s.contact,"source_namespace":s.namespace,"source_id":s.source,"provider_message_id":reply}),
    ))
}

struct Fixture {
    db: Connection,
}
impl Fixture {
    fn new() -> rusqlite::Result<Self> {
        let db = Connection::open_in_memory()?;
        db.execute_batch(include_str!("../tests/fixtures/max_task_reply.sql"))?;
        Ok(Self { db })
    }
    fn read(&self, f: &VerifiedMaxRead<'_>) -> Result<Option<Value>, Unavailable> {
        let query_only: i64 = db(self.db.query_row("PRAGMA query_only", [], |r| r.get(0)))?;
        if query_only != 1 {
            return Err(Unavailable::Refused);
        }
        let tx = db(self.db.unchecked_transaction())?;
        let result = read(&tx, f)?;
        db(tx.commit())?;
        Ok(result)
    }
}

fn seed(fixture: &Fixture, owner: &str, second: bool, valid_hash: bool) {
    seed_with_task(fixture, owner, second, valid_hash, "task")
}
fn seed_with_task(fixture: &Fixture, owner: &str, second: bool, valid_hash: bool, task_id: &str) {
    let tx = &fixture.db;
    tx.execute(
        "INSERT INTO task_mandates VALUES (?,'mandate',?,'actor','max:fixture','max',1)",
        params![owner, task_id],
    )
    .unwrap();
    tx.execute("INSERT INTO task_contact_qualifications VALUES (?,'qualification','project','contact','namespace','catalog','binding','max:fixture','max','fixture-chat','peer')",params![owner]).unwrap();
    let operation = json!({"task_id":task_id,"actor_id":"actor","account_ref":"max:fixture","channel":"max",
        "conversation_id":"fixture-chat","recipient_id":"peer","qualification_id":"qualification","catalog_binding_hash":"binding",
        "mandate_version":1,"content_sha256":sha("fictional outgoing body")});
    let raw = serde_json::to_string(&operation).unwrap();
    let hash = if valid_hash {
        sha(&raw)
    } else {
        "incorrect".to_string()
    };
    for suffix in if second {
        vec!["one", "two"]
    } else {
        vec!["one"]
    } {
        let id = format!("draft-{suffix}");
        let op = format!("op-{suffix}");
        tx.execute(
            "INSERT INTO task_mandate_operations VALUES (?,'mandate',?,1,?,?,'reserved')",
            params![owner, op, hash, raw],
        )
        .unwrap();
        tx.execute("INSERT INTO task_mandate_draft_claims VALUES (?,?,'mandate',?,'qualification',?,'binding')",params![owner,id,op,hash]).unwrap();
        tx.execute("INSERT INTO drafts VALUES (?,?,'fixture-chat','fictional outgoing body','approved','delivered','99')",params![owner,id]).unwrap();
    }
}
#[test]
fn positive_only_exact_historical_receipt_and_mirror() {
    let owner = AdmittedOwner::from_admission("fixture-owner").unwrap();
    let fact = VerifiedMaxRead {
        owner: &owner,
        tool: "userio.channels.read",
        source: "max",
        account: "max:fixture",
        conversation: "fixture-chat",
        peer: "peer",
        message: "fixture-in",
        timestamp: 123.0,
        read_allowed: true,
        ignored: false,
    };
    for (row_owner, two, mirror, expected) in [
        (
            "fixture-owner",
            false,
            true,
            json!({"status":"linked","reason":"exact_replied_to_operation","task_id":"task","operation_id":"op-one","contact_id":"contact","source_namespace":"namespace","source_id":"catalog","provider_message_id":"99"}),
        ),
        (
            "fixture-owner",
            true,
            true,
            outcome("unresolved", "multiple_exact_operation_receipts"),
        ),
        (
            "foreign-owner",
            false,
            true,
            outcome("denied", "orphan_reply_target"),
        ),
        (
            "fixture-owner",
            false,
            false,
            outcome("unresolved", "no_exact_replied_to_operation"),
        ),
    ] {
        let fixture = Fixture::new().unwrap();
        seed(&fixture, row_owner, two, true);
        if !mirror {
            fixture
                .db
                .execute(
                    "UPDATE messages SET deleted_at=1 WHERE direction='outgoing'",
                    [],
                )
                .unwrap();
        }
        assert_eq!(fixture.read(&fact), Err(Unavailable::Refused));
        fixture.db.execute_batch("PRAGMA query_only=ON;").unwrap();
        assert_eq!(fixture.read(&fact), Ok(Some(expected)));
        assert!(fixture
            .db
            .execute("UPDATE messages SET body='forbidden'", [])
            .is_err());
    }
    let invalid = Fixture::new().unwrap();
    seed(&invalid, "fixture-owner", false, false);
    invalid.db.execute_batch("PRAGMA query_only=ON;").unwrap();
    assert_eq!(
        invalid.read(&fact),
        Ok(Some(outcome("unresolved", "no_exact_replied_to_operation")))
    );
}

#[test]
fn hash_consistent_whitespace_only_task_id_is_denied_not_linked() {
    let owner = AdmittedOwner::from_admission("fixture-owner").unwrap();
    let fact = VerifiedMaxRead {
        owner: &owner,
        tool: "userio.channels.read",
        source: "max",
        account: "max:fixture",
        conversation: "fixture-chat",
        peer: "peer",
        message: "fixture-in",
        timestamp: 123.0,
        read_allowed: true,
        ignored: false,
    };
    for task in ["\u{1c}", "\u{1d}", "\u{1e}", "\u{1f}"] {
        let fixture = Fixture::new().unwrap();
        seed_with_task(&fixture, owner.user_id(), false, true, task);
        fixture.db.execute_batch("PRAGMA query_only=ON;").unwrap();
        assert_eq!(
            fixture.read(&fact),
            Ok(Some(outcome("denied", "operation_receipt_scope_invalid")))
        );
    }
}

#[path = "max_message_read_fixture.rs"]
mod message_projection;
