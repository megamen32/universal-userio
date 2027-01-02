//! Source-keyed legacy upload status over the already-admitted personal
//! GET. The no-source legacy provider-factory path is not synthesized here.
use crate::{private_read_target::ParsedReadTarget, AdmittedOwner, NativeReadReply, ReadStore};
use rusqlite::{params, OptionalExtension};
use serde_json::json;

#[path = "source_upload_status.rs"]
mod rows;
use rows::{read_status_in_snapshot, SourceUploadScope, UploadStatusError};

fn reply(status: u16, error: &str) -> NativeReadReply {
    NativeReadReply {
        status,
        body: json!({"error":error}),
    }
}
fn unavailable() -> NativeReadReply {
    reply(503, "read service unavailable")
}

pub(super) fn serve_source_upload_status(
    store: &ReadStore,
    owner: &AdmittedOwner<'_>,
    send: bool,
    parsed: &ParsedReadTarget<'_>,
) -> NativeReadReply {
    let run = || -> Result<NativeReadReply, NativeReadReply> {
        // Legacy outer authenticated GET checks personal login and send,
        // not the unrelated content-read capability.
        if !send {
            return Err(reply(403, "send_capability_disabled"));
        }
        let snapshot = store
            .connection
            .unchecked_transaction()
            .map_err(|_| unavailable())?;
        if !snapshot.is_readonly("main").map_err(|_| unavailable())?
            || !snapshot
                .query_row("PRAGMA query_only", [], |r| r.get::<_, bool>(0))
                .map_err(|_| unavailable())?
            || !crate::owner_read_router::observed_direct_capabilities(&snapshot, owner.user_id())
                .map_err(|_| unavailable())?
                .send()
        {
            return Err(unavailable());
        }
        let raw_id = crate::owner_read_router::decoded_conversation_id(parsed.path, "/uploads")
            .ok_or_else(unavailable)?;
        let conv =
            crate::conversation_identity::lookup_conversation_identity(&snapshot, owner, &raw_id)
                .map_err(|_| unavailable())?
                .ok_or_else(|| reply(404, "conversation_not_found"))?;
        // Python parse_qs drops blank values and rejects duplicate nonblank
        // values and other keys. Owner/identity never come from parameters.
        let mut request = None;
        let mut source = None;
        for (key, value) in parsed.query_pairs() {
            if value.is_empty() {
                continue;
            }
            let slot = match key {
                "request_id" => &mut request,
                "source_message_id" => &mut source,
                _ => return Err(reply(400, "invalid_upload_status_query")),
            };
            if slot.replace(value).is_some() {
                return Err(reply(400, "invalid_upload_status_query"));
            }
        }
        let Some(source) = source else {
            return Err(unavailable());
        };
        let account: Option<(i64, i64)> = snapshot
            .query_row(
                "SELECT enabled,can_reply FROM main.provider_accounts
              WHERE user_id=?1 COLLATE BINARY AND id=?2 COLLATE BINARY",
                params![owner.user_id(), &conv.account_ref],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
            .map_err(|_| unavailable())?;
        let (enabled, can_reply) = account.ok_or_else(|| reply(409, "account_not_found"))?;
        if enabled == 0 || can_reply == 0 {
            return Err(reply(403, "account_capability_disabled"));
        }
        let scope = SourceUploadScope {
            account_ref: &conv.account_ref,
            conversation_id: &conv.id,
            source_message_id: source,
        };
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_err(|_| unavailable())?
            .as_secs_f64();
        let body = read_status_in_snapshot(
            &snapshot,
            owner.user_id(),
            &scope,
            request.unwrap_or(""),
            now,
        )
        .map_err(|error| match error {
            UploadStatusError::Refused(reason) => reply(409, reason),
            UploadStatusError::Unavailable => unavailable(),
        })?;
        snapshot.commit().map_err(|_| unavailable())?;
        Ok(NativeReadReply { status: 200, body })
    };
    run().unwrap_or_else(|reply| reply)
}
