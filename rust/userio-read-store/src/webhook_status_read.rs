//! Existing private incoming-webhook status display only. Never return the
//! stored secret reference itself, cursor, or delivery/attempt machinery.
//! No configuration update, connection to endpoint, or public route.
#[cfg(unix)]
use crate::read_process_startup::trusted_composition::{
    ConfiguredWebhookMetadataReceipt, DirectWebhookMetadataReceipt,
};
use crate::{
    workspace_chat_policy::ReadCapabilityFact,
    workspace_chat_policy_reader::{require_verified_read, WorkspacePolicyReadError},
    AdmittedOwner, ReadStore,
};
use serde_json::{json, Value};

impl ReadStore {
    pub(crate) fn owner_incoming_webhook_status(
        &self,
        owner: &AdmittedOwner<'_>,
        read: ReadCapabilityFact,
    ) -> Result<Value, WorkspacePolicyReadError> {
        require_verified_read(read)?;
        self.project_incoming_webhook_status(owner.user_id())
    }

    /// The configured bearer has a separate exact legacy self-metadata
    /// receipt. This does not bypass the ordinary admitted-resource helper
    /// or create a read capability. Keep the receipt on the same store and
    /// refuse any owner change around the fixed read.
    #[cfg(unix)]
    pub(crate) fn configured_incoming_webhook_status(
        &self,
        receipt: ConfiguredWebhookMetadataReceipt<'_, '_>,
    ) -> Result<Value, WorkspacePolicyReadError> {
        let owner_id = receipt
            .owner_for(self)
            .ok_or(WorkspacePolicyReadError::InvalidStoredFacts)?;
        let body = self.project_incoming_webhook_status(owner_id)?;
        if receipt.owner_for(self) != Some(owner_id) {
            return Err(WorkspacePolicyReadError::InvalidStoredFacts);
        }
        Ok(body)
    }

    /// Identical fixed projection for the staged direct full-personal/web
    /// request. The receipt is bound to the selected store and authenticated
    /// owner, with no caller-supplied owner or manufactured read capability.
    #[cfg(unix)]
    pub(crate) fn direct_incoming_webhook_status(
        &self,
        receipt: DirectWebhookMetadataReceipt<'_>,
    ) -> Result<Value, WorkspacePolicyReadError> {
        let owner_id = receipt
            .owner_for(self)
            .ok_or(WorkspacePolicyReadError::InvalidStoredFacts)?;
        let body = self.project_incoming_webhook_status(owner_id)?;
        if receipt.owner_for(self) != Some(owner_id) {
            return Err(WorkspacePolicyReadError::InvalidStoredFacts);
        }
        Ok(body)
    }

    // One restricted private SQL projection. Only the verified gates
    // above may call it; no public/raw owner ID or credential accessor.
    fn project_incoming_webhook_status(
        &self,
        owner_id: &str,
    ) -> Result<Value, WorkspacePolicyReadError> {
        let snapshot = self.connection.unchecked_transaction()?;
        let result = (|| {
            let mut statement = snapshot.prepare(include_str!("webhook_status_read.sql"))?;
            let mut rows = statement.query([owner_id])?;
            let Some(row) = rows.next()? else {
                return Ok(
                    json!({"configured":false,"enabled":false,"endpoint":"","include_message_text":false,
                    "secret_configured":false,"last_attempt_at":null,"last_success_at":null,"last_error":""}),
                );
            };
            let enabled: i64 = row.get(0)?;
            let endpoint: String = row.get(1)?;
            let include_text: i64 = row.get(2)?;
            // Fixed SQL CASE projects only presence of a valid text value.
            // A malformed cell never becomes a favorable boolean default.
            let secret_configured: i64 = row.get(3)?;
            let last_attempt: Option<f64> = row.get(4)?;
            let last_success: Option<f64> = row.get(5)?;
            let last_error: String = row.get(6)?;
            if rows.next()?.is_some()
                || !matches!(secret_configured, 0 | 1)
                || last_attempt.is_some_and(|v| !v.is_finite())
                || last_success.is_some_and(|v| !v.is_finite())
            {
                return Err(WorkspacePolicyReadError::InvalidStoredFacts);
            }
            Ok(
                json!({"configured":true,"enabled":enabled!=0,"endpoint":endpoint,"include_message_text":include_text!=0,
                "secret_configured":secret_configured==1,"last_attempt_at":last_attempt,"last_success_at":last_success,"last_error":last_error}),
            )
        })();
        snapshot.rollback()?;
        result
    }
}

#[cfg(test)]
#[path = "webhook_status_read_tests.rs"]
mod tests;
