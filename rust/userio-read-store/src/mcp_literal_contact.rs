//! Actual owner-scoped literal contact resolution. No provider lookup,
//! credentials, write permission, chat creation or external traffic.
use crate::{AdmittedOwner, ReadStore};
use rusqlite::{params, OptionalExtension, Transaction};
use serde_json::{json, Value};
use userio_core::contact_projection::{project_literal_contact, LiteralContactError};

fn failure(code: &str) -> Value {
    json!({"ok":false,"error":code,"code":code})
}
fn strip(s: &str) -> &str {
    s.trim_matches(|c: char| c.is_whitespace() || matches!(c, '\u{1c}'..='\u{1f}'))
}

impl ReadStore {
    pub(crate) fn owner_primary_literal_contact_in_snapshot(
        &self,
        owner: &AdmittedOwner<'_>,
        arguments: &Value,
        snapshot: &Transaction<'_>,
    ) -> Result<Value, ()> {
        if !std::ptr::eq(&self.connection, &**snapshot)
            || snapshot.is_autocommit()
            || !self.connection.is_readonly("main").map_err(|_| ())?
            || !snapshot
                .query_row("PRAGMA query_only", [], |r| r.get::<_, bool>(0))
                .map_err(|_| ())?
            || !self
                .inspect_core_read_schema()
                .map_err(|_| ())?
                .issues()
                .is_empty()
        {
            return Err(());
        }
        let account = arguments
            .get("account_ref")
            .and_then(Value::as_str)
            .map(strip)
            .filter(|s| !s.is_empty() && s.chars().count() <= 128)
            .ok_or(())?;
        let identifier = arguments
            .get("identifier")
            .and_then(Value::as_str)
            .map(strip)
            .filter(|s| !s.is_empty() && s.chars().count() <= 256)
            .ok_or(())?;
        // ContactStarter.account(...need_send=False) requires exact owner,
        // id and enabled state, not reply capability or credential_ref.
        let row:Option<(String,i64)>=snapshot.query_row(
            "SELECT provider,enabled FROM main.provider_accounts WHERE user_id=?1 COLLATE BINARY AND id=?2 COLLATE BINARY",
            params![owner.user_id(),account],|r|Ok((r.get(0)?,r.get(1)?)),
        ).optional().map_err(|_|())?;
        let Some((provider, enabled)) = row else {
            return Ok(failure("contact_account_not_found"));
        };
        if enabled == 0 {
            return Ok(failure("contact_account_disabled"));
        }
        match project_literal_contact(&provider, account, identifier) {
            Ok(peer) => Ok(json!({"ok":true,"peer":peer})),
            Err(LiteralContactError::PhoneRequired) => Ok(failure("contact_phone_required")),
            Err(LiteralContactError::MatrixRoomRequired) => {
                Ok(failure("contact_matrix_room_id_required"))
            }
            Err(LiteralContactError::UnsupportedProvider) => Err(()),
        }
    }
}
