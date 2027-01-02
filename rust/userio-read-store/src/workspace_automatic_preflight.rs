//! Existing configured service-account automatic event check, only the
//! cheap owner-scoped facts from a retained read-only snapshot. No summary,
//! event eligibility mutation, worker claim, provider, or model invocation.
use crate::{
    owner_messages_after_metadata::resolve_owner_alias_snapshot,
    secretary_schema_migration::workspace_secretary_base_schema::validate_workspace,
    workspace_automatic_preflight_contract::{automatic_preflight_reason, AutomaticEventFacts},
    workspace_chat_policy::ReadCapabilityFact,
    AdmittedOwner, ReadStore,
};
use rusqlite::{params, OptionalExtension};
use serde_json::{json, Value};

struct EventFacts {
    source: String,
    message_id: String,
    conversation_id: String,
    eligible: bool,
    direction: String,
    sender_is_bot: bool,
    deleted: bool,
    already_read: bool,
    peer: String,
}

impl ReadStore {
    pub(crate) fn configured_automatic_preflight_in_snapshot(
        &self,
        owner: &AdmittedOwner<'_>,
        event_seq: i64,
        read: ReadCapabilityFact,
        snapshot: &rusqlite::Transaction<'_>,
    ) -> Result<Value, ()> {
        if read != ReadCapabilityFact::Enabled
            || event_seq <= 0
            || !std::ptr::eq(&self.connection, &**snapshot)
            || snapshot.is_autocommit()
            || !self.connection.is_readonly("main").map_err(|_| ())?
            || !snapshot
                .query_row("PRAGMA query_only", [], |row| row.get::<_, bool>(0))
                .map_err(|_| ())?
            || !self
                .inspect_core_read_schema()
                .map_err(|_| ())?
                .issues()
                .is_empty()
        {
            return Err(());
        }
        validate_workspace(snapshot).map_err(|_| ())?;
        Self::automatic_preflight_in_admitted_transaction(owner,event_seq,read,snapshot)
    }

    /// Same exact preflight for an already admitted selected write transaction.
    /// No opening, permission grant, or mutation; write caller verifies current
    /// capability and workspace schema before invoking this shared observation.
    pub(crate) fn automatic_preflight_in_admitted_transaction(
        owner:&AdmittedOwner<'_>,event_seq:i64,read:ReadCapabilityFact,
        snapshot:&rusqlite::Transaction<'_>,
    )->Result<Value,()> {
        if read!=ReadCapabilityFact::Enabled||event_seq<=0||snapshot.is_autocommit(){return Err(());}
        // Exact workspace_event joins, but only the metadata that
        // automatic_event_check actually consumes. No sender/body selected.
        let event = snapshot.query_row(
            "SELECT e.source,e.message_id,e.conversation_id,e.eligible,m.direction,m.sender_is_bot,
                    m.deleted_at IS NOT NULL,
                    m.seen_at IS NOT NULL OR COALESCE(m.provider_read=1,0),c.peer_id
             FROM main.workspace_events e
             JOIN main.messages m ON m.user_id=e.user_id AND m.source=e.source AND m.message_id=e.message_id
             JOIN main.conversations c ON c.user_id=e.user_id AND c.id=e.conversation_id
             WHERE e.user_id=?1 COLLATE BINARY AND e.seq=?2",
            params![owner.user_id(),event_seq],
            |r| Ok(EventFacts{
                source:r.get(0)?,message_id:r.get(1)?,conversation_id:r.get(2)?,
                eligible:r.get::<_,i64>(3)?!=0,direction:r.get(4)?,sender_is_bot:r.get::<_,i64>(5)?!=0,
                deleted:r.get(6)?,already_read:r.get(7)?,peer:r.get(8)?,
            }),
        ).optional().map_err(|_| ())?.ok_or(())?;
        // Legacy evaluate_workspace_event first resolves one alias, then
        // evaluate_workspace_chat independently resolves one alias again.
        // Eligibility is the event's original source/message id joined on
        // the first resolved conversation, not arbitrary policy allowance.
        let conversation = resolve_owner_alias_snapshot(snapshot, owner, &event.conversation_id)
            .map_err(|_| ())?;
        let policy = Self::workspace_policy_for_conversation_id_in_snapshot(
            owner,
            &conversation,
            read,
            snapshot,
        )
        .map_err(|_| ())?;
        let eligible = event.conversation_id == conversation
            && event.eligible
            && event.direction == "incoming"
            && !event.deleted;
        let allowed = policy.get("allowed").and_then(Value::as_bool).ok_or(())? && eligible;
        let paused: Option<String> = snapshot
            .query_row(
                "SELECT value FROM main.user_preferences
             WHERE user_id=?1 COLLATE BINARY AND key='automatic_ai_paused' COLLATE BINARY",
                [owner.user_id()],
                |r| r.get(0),
            )
            .optional()
            .map_err(|_| ())?;
        let facts = AutomaticEventFacts {
            paused: paused.as_deref() == Some("1"),
            sender_is_bot: event.sender_is_bot,
            source: &event.source,
            peer: &event.peer,
            deleted: event.deleted,
            already_read: event.already_read,
            policy_allowed: allowed,
        };
        let reason = automatic_preflight_reason(facts, || {
            // Legacy owner_messages_after uses the original event chat,
            // not the later policy alias, and a source-less unique anchor.
            Self::owner_messages_after_metadata_in_snapshot(
                owner,
                &event.conversation_id,
                &event.message_id,
                snapshot,
            )
            .map(|rows| !rows.is_empty())
            .map_err(|_| ())
        })?;
        Ok(json!({"needed":reason.is_empty(),"reason":reason,"event_seq":event_seq}))
    }
}
