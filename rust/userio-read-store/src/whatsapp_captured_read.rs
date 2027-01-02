//! Native WhatsApp read-only projections from already captured rows.
//! No provider, session lookup, drain, acknowledgement, database, or admission.
//! Existing caller must supply the complete bounded and already-admitted inbox snapshot.
use serde_json::Value;
pub use userio_core::WhatsAppProjectionError;

/// Exact SDK stable display reference from the existing pinned SHA-256
/// implementation, not a credential, route identity, or authorization proof.
pub fn recent(
    captured: &Value, chat: &str, limit: Option<i64>,
) -> Result<Vec<Value>, WhatsAppProjectionError> {
    userio_core::project_captured_whatsapp_history(
        captured, chat, limit, &|opaque_id| Some(crate::sms_read_adapter::stable_ref_id(opaque_id)),
    )
}

/// Select chat summaries from the same immutable captured snapshot.
pub fn list(captured: &Value) -> Result<Vec<Value>, WhatsAppProjectionError> {
    userio_core::project_captured_whatsapp_chats(captured, &|opaque_id| {
        Some(crate::sms_read_adapter::stable_ref_id(opaque_id))
    })
}

/// Select one exact chat and stable display ID, retaining arrival-first
/// duplicate behavior. Missing or another chat's ID returns None.
pub fn one(
    captured: &Value,
    chat: &str,
    id: u64,
) -> Result<Option<Value>, WhatsAppProjectionError> {
    userio_core::project_captured_whatsapp_message(captured, chat, id, &|opaque_id| {
        Some(crate::sms_read_adapter::stable_ref_id(opaque_id))
    })
}
