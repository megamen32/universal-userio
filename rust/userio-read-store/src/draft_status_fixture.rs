//! Test-only existing draft counter-read, no expiry effect, claim, receipt
//! interpretation or new authority. Requires already-admitted exact scope.
use crate::AdmittedOwner;
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

#[derive(Clone, Copy)]
enum Entry {
    Http,
    Mcp,
}
#[derive(Clone, Copy)]
enum Scope<'a> {
    DirectOwner,
    VerifiedScoped {
        account: &'a str,
        conversation: &'a str,
        read_write: bool,
    },
    Unsupported,
}
struct VerifiedStatus<'a> {
    owner: &'a AdmittedOwner<'a>,
    entry: Entry,
    route: &'a str,
    arguments: &'a Value,
    admitted: bool,
    read_only: bool,
    meeting: bool,
    send_capability: bool,
    scope: Scope<'a>,
}
struct ExpiryObservation<'a> {
    request: &'a VerifiedStatus<'a>,
    owner: &'a str,
    completed: bool,
}
#[derive(Debug, PartialEq)]
enum Status {
    Http(u16, Value, bool),
    Mcp(Value),
}
#[derive(Debug, PartialEq)]
enum Unavailable {
    MissingProof,
    Storage,
}
fn db<T>(r: rusqlite::Result<T>) -> Result<T, Unavailable> {
    r.map_err(|_| Unavailable::Storage)
}
fn error(request: &VerifiedStatus<'_>, message: &str) -> Status {
    envelope(request, json!({"ok":false,"error":message}))
}
fn envelope(request: &VerifiedStatus<'_>, payload: Value) -> Status {
    match request.entry {
        Entry::Http => {
            if payload["ok"] == true {
                Status::Http(200, payload["draft"].clone(), true)
            } else {
                Status::Http(409, payload, true)
            }
        }
        Entry::Mcp => Status::Mcp(payload),
    }
}
fn truth(v: Option<&Value>) -> bool {
    match v {
        None | Some(Value::Null) => false,
        Some(Value::Bool(v)) => *v,
        Some(Value::String(v)) => !v.is_empty(),
        Some(Value::Array(v)) => !v.is_empty(),
        Some(Value::Object(v)) => !v.is_empty(),
        Some(Value::Number(v)) => v.as_f64() != Some(0.0),
    }
}
fn table_exists(tx: &Connection, table: &str) -> Result<bool, Unavailable> {
    db(tx
        .query_row(
            "SELECT 1 FROM sqlite_master WHERE type='table' AND name=?",
            [table],
            |_| Ok(()),
        )
        .optional())
    .map(|r| r.is_some())
}
fn read(
    tx: &Connection,
    request: &VerifiedStatus<'_>,
    expiry: Option<&ExpiryObservation<'_>>,
) -> Result<Status, Unavailable> {
    if !request.admitted
        || !matches!(
            (request.entry, request.route),
            (Entry::Http, "/v1/drafts/status") | (Entry::Mcp, "userio.draft.status")
        )
    {
        return Err(Unavailable::MissingProof);
    }
    let Some(raw) = request.arguments.as_object() else {
        return Err(Unavailable::MissingProof);
    };
    let mut args = raw.clone();
    if matches!(request.entry, Entry::Http) {
        for value in args.values_mut() {
            let Some(values) = value.as_array() else {
                return Err(Unavailable::MissingProof);
            };
            if values.len() != 1 {
                return Ok(Status::Http(
                    400,
                    json!({"error":"invalid_draft_status_query"}),
                    false,
                ));
            }
            if !values[0].is_string() {
                return Err(Unavailable::MissingProof);
            }
            *value = values[0].clone();
        }
    }
    if request.read_only {
        return Ok(error(request, "read_only_token"));
    }
    if request.meeting {
        return Ok(error(request, "draft_scope_denied"));
    }
    if !request.send_capability {
        return Ok(error(request, "send_capability_disabled"));
    }
    if args
        .keys()
        .any(|key| !matches!(key.as_str(), "conversation_id" | "draft_id" | "request_id"))
    {
        return Ok(error(request, "invalid_draft_status_arguments"));
    }
    let cid = args.get("conversation_id").and_then(Value::as_str);
    let id = args.get("draft_id");
    let rid = args.get("request_id");
    if cid.is_none_or(|v| v.is_empty()) || truth(id) == truth(rid) {
        return Ok(error(request, "exact_chat_and_draft_or_request_required"));
    }
    let cid = cid.unwrap();
    let draft_id = if truth(rid) {
        let Some(rid) = rid.and_then(Value::as_str) else {
            return Ok(error(request, "request_id_required"));
        };
        if !(16..=80).contains(&rid.len())
            || !rid
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
        {
            return Ok(error(request, "request_id_required"));
        }
        format!(
            "draft_web_{:x}",
            Sha256::digest(format!("{}:{}", request.owner.user_id(), rid).as_bytes())
        )
    } else {
        let Some(id) = id.and_then(Value::as_str) else {
            return Ok(error(request, "invalid_draft_id"));
        };
        if id.chars().count() > 256 {
            return Ok(error(request, "invalid_draft_id"));
        }
        id.to_string()
    };
    // Legacy Store.conversation performs owner-wide expiry before its
    // read. It is not safe to silently omit that prerequisite.
    let Some(expiry) = expiry else {
        return Err(Unavailable::MissingProof);
    };
    if !std::ptr::eq(expiry.request, request)
        || expiry.owner != request.owner.user_id()
        || !expiry.completed
    {
        return Err(Unavailable::MissingProof);
    }
    let user = request.owner.user_id();
    let conversation: Option<(String, String)> = db(tx
        .query_row(
            "SELECT id,account_ref FROM conversations WHERE user_id=?1 AND id=COALESCE(
         (SELECT canonical_id FROM phone_conversation_aliases WHERE user_id=?1 AND old_id=?2),?2)",
            params![user, cid],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional())?;
    let Some((conversation, account)) = conversation else {
        return Ok(error(request, "conversation_not_found"));
    };
    match request.scope {
        Scope::DirectOwner => {}
        Scope::VerifiedScoped {
            account: bound_account,
            conversation: bound_chat,
            read_write: true,
        } if account == bound_account && conversation == bound_chat => {}
        Scope::VerifiedScoped { .. } => return Ok(error(request, "draft_scope_denied")),
        Scope::Unsupported => return Err(Unavailable::MissingProof),
    }
    let row:Option<(String,String,String,Option<String>,String)>=db(tx.query_row(
        "SELECT conversation_id,body,status,outbox_receipt,media_ids FROM drafts WHERE user_id=? AND id=?",
        params![user,draft_id],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?))).optional())?;
    let Some((draft_chat, body, status, receipt, media)) = row else {
        return Ok(envelope(
            request,
            json!({"ok":true,"draft":{"state":"absent"}}),
        ));
    };
    if draft_chat != conversation {
        return Ok(error(request, "draft_not_found"));
    }
    let mut uploads: Vec<String> =
        serde_json::from_str(&media).map_err(|_| Unavailable::MissingProof)?;
    // Exact legacy table order; copy only upload IDs, never stored data.
    for table in ["vk_web_files", "max_web_files"] {
        if table_exists(tx, table)? {
            let mut statement = db(tx.prepare(&format!(
                "SELECT upload_id FROM {table} WHERE user_id=? AND draft_id=?"
            )))?;
            let rows = db(statement.query_map(params![user, draft_id], |r| r.get::<_, String>(0)))?;
            uploads.extend(db(rows.collect::<rusqlite::Result<Vec<_>>>())?);
        }
    }
    // Status and raw stored receipt remain independent; do not infer sent,
    // successful delivery, retry permission or an idempotency key.
    Ok(envelope(
        request,
        json!({"ok":true,"draft":{"state":"present","id":draft_id,"conversation_id":conversation,
        "body":body,"status":status,"receipt":receipt.filter(|v|!v.is_empty()),"attachment_upload_ids":uploads}}),
    ))
}
struct Fixture {
    db: Connection,
}
impl Fixture {
    fn new() -> rusqlite::Result<Self> {
        let db = Connection::open_in_memory()?;
        db.execute_batch(include_str!(
            "../tests/fixtures/draft_status_counter_read.sql"
        ))?;
        Ok(Self { db })
    }
    fn read(
        &self,
        request: &VerifiedStatus<'_>,
        expiry: Option<&ExpiryObservation<'_>>,
    ) -> Result<Status, Unavailable> {
        let query_only: i64 = db(self.db.query_row("PRAGMA query_only", [], |row| row.get(0)))?;
        if query_only != 1 {
            return Err(Unavailable::MissingProof);
        }
        let tx = db(self.db.unchecked_transaction())?;
        let result = read(&tx, request, expiry)?;
        db(tx.commit())?;
        Ok(result)
    }
}

#[test]
fn same_owner_exact_counter_read_no_delivery_inference() {
    let owner = AdmittedOwner::from_admission("fictional-owner").unwrap();
    let args = json!({"conversation_id":"alias","draft_id":"draft"});
    let request = VerifiedStatus {
        owner: &owner,
        entry: Entry::Mcp,
        route: "userio.draft.status",
        arguments: &args,
        admitted: true,
        read_only: false,
        meeting: false,
        send_capability: true,
        scope: Scope::DirectOwner,
    };
    let fixture = Fixture::new().unwrap();
    fixture.db.execute_batch("PRAGMA query_only=ON;").unwrap();
    assert_eq!(fixture.read(&request, None), Err(Unavailable::MissingProof));
    let proof = ExpiryObservation {
        request: &request,
        owner: "fictional-owner",
        completed: true,
    };
    let expected: Value = serde_json::from_str(include_str!(
        "../tests/fixtures/draft_status_counter_read.json"
    ))
    .unwrap();
    assert_eq!(
        fixture.read(&request, Some(&proof)),
        Ok(Status::Mcp(expected["present"].clone()))
    );
    let args = json!({"conversation_id":["alias"],"draft_id":["missing"]});
    let request = VerifiedStatus {
        owner: &owner,
        entry: Entry::Http,
        route: "/v1/drafts/status",
        arguments: &args,
        admitted: true,
        read_only: false,
        meeting: false,
        send_capability: true,
        scope: Scope::VerifiedScoped {
            account: "account",
            conversation: "canonical",
            read_write: true,
        },
    };
    let proof = ExpiryObservation {
        request: &request,
        owner: "fictional-owner",
        completed: true,
    };
    assert_eq!(
        fixture.read(&request, Some(&proof)),
        Ok(Status::Http(200, json!({"state":"absent"}), true))
    );
    let args = json!({"conversation_id":["alias","canonical"],"draft_id":["draft"]});
    let request = VerifiedStatus {
        owner: &owner,
        entry: Entry::Http,
        route: "/v1/drafts/status",
        arguments: &args,
        admitted: true,
        read_only: false,
        meeting: false,
        send_capability: true,
        scope: Scope::DirectOwner,
    };
    assert_eq!(
        fixture.read(&request, None),
        Ok(Status::Http(
            400,
            json!({"error":"invalid_draft_status_query"}),
            false
        ))
    );
}

#[test]
fn request_id_and_scope_do_not_infer_receipt_or_reveal_other_chat() {
    let owner = AdmittedOwner::from_admission("fictional-owner").unwrap();
    let fixture = Fixture::new().unwrap();
    fixture.db.execute_batch("PRAGMA query_only=ON;").unwrap();
    let args = json!({"conversation_id":"alias","request_id":"fictional-request"});
    let request = VerifiedStatus {
        owner: &owner,
        entry: Entry::Mcp,
        route: "userio.draft.status",
        arguments: &args,
        admitted: true,
        read_only: false,
        meeting: false,
        send_capability: true,
        scope: Scope::DirectOwner,
    };
    let proof = ExpiryObservation {
        request: &request,
        owner: "fictional-owner",
        completed: true,
    };
    let expected: Value = serde_json::from_str(include_str!(
        "../tests/fixtures/draft_status_counter_read.json"
    ))
    .unwrap();
    assert_eq!(
        fixture.read(&request, Some(&proof)),
        Ok(Status::Mcp(expected["approved"].clone()))
    );
    let args = json!({"conversation_id":"alias","draft_id":"wrong-chat"});
    let request = VerifiedStatus {
        owner: &owner,
        entry: Entry::Mcp,
        route: "userio.draft.status",
        arguments: &args,
        admitted: true,
        read_only: false,
        meeting: false,
        send_capability: true,
        scope: Scope::DirectOwner,
    };
    let proof = ExpiryObservation {
        request: &request,
        owner: "fictional-owner",
        completed: true,
    };
    assert_eq!(
        fixture.read(&request, Some(&proof)),
        Ok(error(&request, "draft_not_found"))
    );
    let request = VerifiedStatus {
        owner: &owner,
        entry: Entry::Mcp,
        route: "userio.draft.status",
        arguments: &args,
        admitted: true,
        read_only: false,
        meeting: false,
        send_capability: true,
        scope: Scope::VerifiedScoped {
            account: "account",
            conversation: "canonical",
            read_write: false,
        },
    };
    let proof = ExpiryObservation {
        request: &request,
        owner: "fictional-owner",
        completed: true,
    };
    assert_eq!(
        fixture.read(&request, Some(&proof)),
        Ok(error(&request, "draft_scope_denied"))
    );
}
