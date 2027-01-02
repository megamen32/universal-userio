//! Internal partial adapter for the existing public account projection.
//! The admitted owner and exact public row come from the trusted list boundary.
//! Public account columns and the existing display-only binding category come
//! from the exact admitted owner/account row. No raw credential reference
//! leaves SQLite; only the legacy public Gmail alias may be projected.
//! Missing or changed evidence still refuses the entire account list.
use super::{
    owner_account_classifier::{classify_public_account, disconnect_without_binding, source_without_binding, VerifiedBindingKind},
    PublicAccountMetadata, PublicAccountRow,
};
use crate::{AdmittedOwner, ReadStore};
use rusqlite::{params, OptionalExtension};

#[derive(Debug)]
pub(crate) enum PublicAccountFactsError {
    InvalidScope,
    NotFound,
    BindingFactRequired,
    Storage(rusqlite::Error),
}

impl From<rusqlite::Error> for PublicAccountFactsError {
    fn from(error: rusqlite::Error) -> Self {
        Self::Storage(error)
    }
}

// Exact legacy prefix semantics, with binary comparison even if a fixture or
// database declares a different collation. This is display classification,
// never a provider binding, credential lookup, or capability decision.
const BINDING_FACT_QUERY: &str = r#"
SELECT id,provider,display_name,can_read,can_reply,enabled,
    CASE
        WHEN typeof(credential_ref)!='text' THEN NULL
        WHEN substr(credential_ref,1,length('telegram-qr:account-')) COLLATE BINARY='telegram-qr:account-' THEN 'telegram_qr_account'
        WHEN substr(credential_ref,1,length('chatgpt-session:')) COLLATE BINARY='chatgpt-session:' THEN 'chatgpt_session'
        WHEN substr(credential_ref,1,length('himalaya:')) COLLATE BINARY='himalaya:' THEN 'himalaya'
        WHEN substr(credential_ref,1,length('connector:')) COLLATE BINARY='connector:' THEN 'connector'
        WHEN substr(credential_ref,1,length('sms-agent:')) COLLATE BINARY='sms-agent:' THEN 'sms_agent'
        WHEN credential_ref COLLATE BINARY='sms-native:default' THEN 'sms_native_default'
        WHEN substr(credential_ref,1,length('sms-native:')) COLLATE BINARY='sms-native:' THEN 'sms_native_other'
        WHEN substr(credential_ref,1,length('env:')) COLLATE BINARY='env:' THEN 'environment'
        WHEN substr(credential_ref,1,length('telemost:')) COLLATE BINARY='telemost:' THEN 'telemost'
        ELSE 'other'
    END AS binding_kind,
    CASE WHEN provider COLLATE BINARY='gmail' AND typeof(credential_ref)='text'
          AND substr(credential_ref,1,length('himalaya:')) COLLATE BINARY='himalaya:'
         THEN substr(credential_ref,length('himalaya:')+1) ELSE '' END AS public_alias
FROM main.provider_accounts WHERE user_id COLLATE BINARY=?1 AND id COLLATE BINARY=?2
"#;

impl ReadStore {
    /// Existing account-list display metadata, with a binding observation only
    /// when the binding-independent public result is insufficient.
    pub(crate) fn public_metadata_for_account(
        &self,
        owner: &AdmittedOwner<'_>,
        row: &PublicAccountRow,
    ) -> Result<PublicAccountMetadata, PublicAccountFactsError> {
        match self.public_metadata_without_binding(owner, row) {
            Err(PublicAccountFactsError::BindingFactRequired) => (),
            result => return result,
        }
        let mut stmt = self.connection.prepare(BINDING_FACT_QUERY)?;
        let mut records = stmt.query(params![owner.user_id(), row.id])?;
        let record = records.next()?.ok_or(PublicAccountFactsError::NotFound)?;
        let stored = PublicAccountRow {
            id: record.get(0)?,
            provider: record.get(1)?,
            display_name: record.get(2)?,
            can_read: record.get::<_, i64>(3)? != 0,
            can_reply: record.get::<_, i64>(4)? != 0,
            enabled: record.get::<_, i64>(5)? != 0,
        };
        let category: Option<String> = record.get(6)?;
        let alias: String = record.get(7)?;
        if records.next()?.is_some()
            || stored.id != row.id
            || stored.provider != row.provider
            || stored.display_name != row.display_name
            || stored.can_read != row.can_read
            || stored.can_reply != row.can_reply
            || stored.enabled != row.enabled
        {
            return Err(PublicAccountFactsError::InvalidScope);
        }
        use VerifiedBindingKind as Kind;
        let binding = match category.as_deref() {
            Some("telegram_qr_account") => Kind::TelegramQrAccount,
            Some("chatgpt_session") => Kind::ChatGptSession,
            Some("himalaya") => Kind::Himalaya { public_alias: &alias },
            Some("connector") => Kind::Connector,
            Some("sms_agent") => Kind::SmsAgent,
            Some("sms_native_default") => Kind::SmsNativeDefault,
            Some("sms_native_other") => Kind::SmsNativeOther,
            Some("environment") => Kind::Environment,
            Some("telemost") => Kind::Telemost,
            Some("other") => Kind::Other,
            _ => return Err(PublicAccountFactsError::BindingFactRequired),
        };
        Ok(classify_public_account(owner, &stored, binding))
    }

    /// Produce the complete public metadata only when every required field is
    /// independent of the unavailable binding facts. The existing account
    /// visibility/capability filter still belongs to the outer list adapter.
    /// No public activation or permission to disconnect is implied.
    pub(crate) fn public_metadata_without_binding(
        &self,
        owner: &AdmittedOwner<'_>,
        row: &PublicAccountRow,
    ) -> Result<PublicAccountMetadata, PublicAccountFactsError> {
        if row.id.is_empty() || row.provider.is_empty() {
            return Err(PublicAccountFactsError::InvalidScope);
        }
        // Exact single owner/account row readback, not a discovery query.
        // Match every existing public field to the authoritative list row.
        let stored = self
            .connection
            .query_row(
                "SELECT id,provider,display_name,can_read,can_reply,enabled
             FROM provider_accounts WHERE user_id=?1 AND id=?2",
                params![owner.user_id(), row.id],
                |r| {
                    Ok(PublicAccountRow {
                        id: r.get(0)?,
                        provider: r.get(1)?,
                        display_name: r.get(2)?,
                        can_read: r.get::<_, i64>(3)? != 0,
                        can_reply: r.get::<_, i64>(4)? != 0,
                        enabled: r.get::<_, i64>(5)? != 0,
                    })
                },
            )
            .optional()?
            .ok_or(PublicAccountFactsError::NotFound)?;
        if stored.id != row.id
            || stored.provider != row.provider
            || stored.display_name != row.display_name
            || stored.can_read != row.can_read
            || stored.can_reply != row.can_reply
            || stored.enabled != row.enabled
        {
            return Err(PublicAccountFactsError::InvalidScope);
        }

        // All three public metadata parts need a complete known result before
        // returning any of it. Exact SMS transport and Gmail alias need the
        // genuine binding fact; most other disconnect classes do as well.
        let source =
            source_without_binding(&stored).ok_or(PublicAccountFactsError::BindingFactRequired)?;
        let disconnect = disconnect_without_binding(&stored)
            .ok_or(PublicAccountFactsError::BindingFactRequired)?;
        if stored.provider == "sms" {
            return Err(PublicAccountFactsError::BindingFactRequired);
        }
        Ok(PublicAccountMetadata {
            owner: owner.user_id().into(),
            id: stored.id,
            provider: stored.provider,
            source,
            disconnect,
            sms_transport: None,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rusqlite::Connection;
    use serde_json::{json, Value};

    fn public_row(case: &Value) -> PublicAccountRow {
        PublicAccountRow {
            id: case["account_id"].as_str().unwrap().into(),
            provider: case["provider"].as_str().unwrap().into(),
            display_name: "Fixture account".into(),
            can_read: true,
            can_reply: false,
            enabled: false,
        }
    }
    fn store(row: &PublicAccountRow) -> ReadStore {
        let connection = Connection::open_in_memory().unwrap();
        // Intentionally no credential_ref column: the real new adapter
        // must never request it, even indirectly.
        connection
            .execute_batch(
                "CREATE TABLE provider_accounts(
            user_id TEXT NOT NULL,id TEXT NOT NULL,provider TEXT NOT NULL,
            display_name TEXT NOT NULL,can_read INTEGER NOT NULL,
            can_reply INTEGER NOT NULL,enabled INTEGER NOT NULL,PRIMARY KEY(user_id,id));",
            )
            .unwrap();
        connection
            .execute(
                "INSERT INTO provider_accounts VALUES (?,?,?,?,?,?,?)",
                params![
                    "fixture-owner",
                    row.id,
                    row.provider,
                    row.display_name,
                    1,
                    0,
                    0,
                ],
            )
            .unwrap();
        connection
            .execute(
                "INSERT INTO provider_accounts VALUES (?,?,?,?,?,?,?)",
                params![
                    "foreign-owner",
                    row.id,
                    row.provider,
                    "Foreign account",
                    1,
                    1,
                    1,
                ],
            )
            .unwrap();
        connection.execute_batch("PRAGMA query_only=ON;").unwrap();
        ReadStore { connection }
    }
    fn cases() -> Value {
        serde_json::from_str(include_str!(
            "../tests/fixtures/owner_account_public_facts.json"
        ))
        .unwrap()
    }
    #[test]
    fn exact_public_scope_metadata_exists_only_for_binding_independent_legacy_cases() {
        let owner = AdmittedOwner::from_admission("fixture-owner").unwrap();
        let fixture = cases();
        let all = fixture.as_array().unwrap();
        assert_eq!(all.len(), 19);
        for case in all {
            let row = public_row(case);
            let store = store(&row);
            let result = store.public_metadata_without_binding(&owner, &row);
            if case["expected"].is_null() {
                assert!(
                    matches!(result, Err(PublicAccountFactsError::BindingFactRequired)),
                    "{}",
                    case["id"]
                );
                continue;
            }
            let metadata = result.unwrap();
            assert_eq!(metadata.owner, owner.user_id());
            assert_eq!(metadata.id, row.id);
            assert_eq!(metadata.provider, row.provider);
            let reason = metadata.disconnect.text();
            let mut projected = json!({
                "source":metadata.source,
                "can_disconnect":reason.is_empty(),
                "disconnect_reason":reason,
            });
            if let Some(transport) = metadata.sms_transport {
                projected["transport"] = json!(transport.text());
            }
            assert_eq!(projected, case["expected"], "{}", case["id"]);
        }
    }

    #[test]
    fn refuses_missing_or_stale_public_row_and_foreign_owner() {
        let owner = AdmittedOwner::from_admission("fixture-owner").unwrap();
        let absent = AdmittedOwner::from_admission("absent").unwrap();
        let foreign = AdmittedOwner::from_admission("foreign-owner").unwrap();
        let fixture = cases();
        let row = public_row(&fixture[0]);
        let store = store(&row);
        assert!(matches!(
            store.public_metadata_without_binding(&absent, &row),
            Err(PublicAccountFactsError::NotFound)
        ));
        assert!(matches!(
            store.public_metadata_without_binding(&foreign, &row),
            Err(PublicAccountFactsError::InvalidScope)
        ));
        for stale in [
            PublicAccountRow {
                display_name: "Changed".into(),
                ..public_row(&fixture[0])
            },
            PublicAccountRow {
                provider: "telegram".into(),
                ..public_row(&fixture[0])
            },
            PublicAccountRow {
                can_reply: true,
                ..public_row(&fixture[0])
            },
            PublicAccountRow {
                enabled: true,
                ..public_row(&fixture[0])
            },
        ] {
            assert!(matches!(
                store.public_metadata_without_binding(&owner, &stale),
                Err(PublicAccountFactsError::InvalidScope)
            ));
        }
        let blank = ReadStore {
            connection: Connection::open_in_memory().unwrap(),
        };
        assert!(matches!(
            blank.public_metadata_without_binding(&owner, &row),
            Err(PublicAccountFactsError::Storage(_))
        ));
    }
}
