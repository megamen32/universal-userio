//! Internal partial adapter for the existing public account projection.
//! The admitted owner and exact public row come from the trusted list boundary.
//! This method reads only the already-public account columns for that owner/id;
//! it does not select, derive or inspect raw credential references.
//! A metadata class dependent on a missing verified binding fact is unavailable,
//! never a fabricated Other class or partial successful account-list response.
use super::{
    owner_account_classifier::{disconnect_without_binding, source_without_binding},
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

impl ReadStore {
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
