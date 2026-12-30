//! Native WhatsApp recent-history projection from already captured rows.
//! No provider, session lookup, drain, acknowledgement, database, or admission.
//! Existing caller must supply the complete already-admitted inbox snapshot.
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
