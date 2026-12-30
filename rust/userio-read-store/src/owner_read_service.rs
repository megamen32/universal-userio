//! Internal owner-only read service composition. This is not an authentication
//! implementation, a public API, or a delegated-scope endpoint. The actual
//! HTTP owner-session admission, read capability and operation-specific checks
//! remain a required adapter; there is deliberately no production impl here.
//! In Python, /v1/conversations gates read and then adds placeholder and
//! workspace policy enrichment; /v1/accounts has further account admission;
//! service cursor/identity lookups are internal parts of other operations.
//! This dispatch returns the local store portion only, not those final responses.

use crate::{
    conversations::{ConversationListError, ConversationListRow},
    AdmittedOwner, ConversationIdentity, ReadCursor, ReadStore,
};

#[derive(Debug)]
pub(crate) enum OwnerReadRequest<'a> {
    ConversationIdentity {
        conversation_id: &'a str,
    },
    Conversations {
        source: Option<&'a str>,
        exact_source: bool,
        limit: i64,
        account_ref: Option<&'a str>,
        conversation_ids: Option<&'a [String]>,
    },
    Cursor {
        conversation_id: &'a str,
        message_id: &'a str,
    },
    AccountFreshness {
        source: &'a str,
        account_ref: &'a str,
    },
    /// The HTTP-shaped request requires the dedicated effect-aware handler.
    PhoneHistory {
        conversation_id: &'a str,
        decoded_query: &'a [(&'a str, &'a str)],
    },
}

#[derive(Debug)]
pub(crate) enum OwnerReadResponse {
    ConversationIdentity(Option<ConversationIdentity>),
    Conversations(Vec<ConversationListRow>),
    Cursor(Option<ReadCursor>),
    AccountFreshness(Option<f64>),
}

#[derive(Debug)]
pub(crate) enum OwnerReadError {
    Denied,
    ReadCapabilityDisabled,
    InvalidQuery,
    Storage(rusqlite::Error),
}

impl From<rusqlite::Error> for OwnerReadError {
    fn from(error: rusqlite::Error) -> Self {
        Self::Storage(error)
    }
}

/// The integration adapter must bind the already-admitted *owner session* to
/// this exact request, verify the existing read capability and the original
/// operation-specific admission, then return that same admitted owner. Never
/// implement this using a request-supplied user ID, default user, or the mere
/// presence of a credential. Delegated grants must NOT use this owner-only
/// boundary (legacy source-wide freshness can reveal wider owner metadata).
/// No production implementation is provided by this crate.
pub(crate) trait OwnerReadAdmission<'a> {
    fn admit_owner_read(
        &self,
        request: &OwnerReadRequest<'_>,
    ) -> Result<&'a AdmittedOwner<'a>, OwnerReadError>;
}

/// Admission runs before the first SQLite access, using the very same immutable
/// selection later executed. Storage errors remain distinct from denial and
/// missing rows. There is no retry, fallback, write or provider side effect.
pub(crate) fn execute_owner_read<'a>(
    store: &ReadStore,
    admission: &impl OwnerReadAdmission<'a>,
    request: OwnerReadRequest<'_>,
) -> Result<OwnerReadResponse, OwnerReadError> {
    let owner = admission.admit_owner_read(&request)?;
    Ok(match request {
        OwnerReadRequest::ConversationIdentity { conversation_id } => {
            OwnerReadResponse::ConversationIdentity(
                store.conversation_identity(owner, conversation_id)?,
            )
        }
        OwnerReadRequest::Conversations {
            source,
            exact_source,
            limit,
            account_ref,
            conversation_ids,
        } => OwnerReadResponse::Conversations(
            store
                .conversations(
                    owner,
                    source,
                    exact_source,
                    limit,
                    account_ref,
                    conversation_ids,
                )
                .map_err(|error| match error {
                    ConversationListError::InvalidLimit | ConversationListError::TooManyIds => {
                        OwnerReadError::InvalidQuery
                    }
                    ConversationListError::Storage(error) => OwnerReadError::Storage(error),
                })?,
        ),
        OwnerReadRequest::Cursor {
            conversation_id,
            message_id,
        } => OwnerReadResponse::Cursor(store.read_cursor(owner, conversation_id, message_id)?),
        OwnerReadRequest::AccountFreshness {
            source,
            account_ref,
        } => OwnerReadResponse::AccountFreshness(store.latest_message_at(
            owner,
            source,
            account_ref,
        )?),
        // Never allow this effect-free dispatcher to produce a phone HTTP response.
        OwnerReadRequest::PhoneHistory { .. } => return Err(OwnerReadError::InvalidQuery),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use rusqlite::Connection;

    // Test-only adapter stands in for the existing trusted owner-session gate.
    // It never parses credentials or represents production admission policy.
    struct CursorOnly<'a> {
        owner: &'a AdmittedOwner<'a>,
        enabled: bool,
    }
    impl<'a> OwnerReadAdmission<'a> for CursorOnly<'a> {
        fn admit_owner_read(
            &self,
            request: &OwnerReadRequest<'_>,
        ) -> Result<&'a AdmittedOwner<'a>, OwnerReadError> {
            match request {
                OwnerReadRequest::Cursor {
                    conversation_id: "old",
                    ..
                } if self.enabled => Ok(self.owner),
                _ => Err(OwnerReadError::Denied),
            }
        }
    }

    #[test]
    fn admission_precedes_database_and_denial_never_becomes_empty() {
        let store = ReadStore {
            connection: Connection::open_in_memory().unwrap(),
        };
        let owner = AdmittedOwner::from_admission("owner-a").unwrap();
        let denied = CursorOnly {
            owner: &owner,
            enabled: false,
        };
        let allowed = CursorOnly {
            owner: &owner,
            enabled: true,
        };
        let request = || OwnerReadRequest::Cursor {
            conversation_id: "old",
            message_id: "target",
        };
        assert!(matches!(
            execute_owner_read(&store, &denied, request()),
            Err(OwnerReadError::Denied)
        ));
        assert!(matches!(
            execute_owner_read(&store, &allowed, request()),
            Err(OwnerReadError::Storage(_))
        ));
        assert!(matches!(
            execute_owner_read(
                &store,
                &allowed,
                OwnerReadRequest::ConversationIdentity {
                    conversation_id: "old"
                }
            ),
            Err(OwnerReadError::Denied)
        ));
        assert!(matches!(
            execute_owner_read(
                &store,
                &allowed,
                OwnerReadRequest::Conversations {
                    source: None,
                    exact_source: false,
                    limit: 100,
                    account_ref: None,
                    conversation_ids: None
                }
            ),
            Err(OwnerReadError::Denied)
        ));
        assert!(matches!(
            execute_owner_read(
                &store,
                &allowed,
                OwnerReadRequest::AccountFreshness {
                    source: "phone",
                    account_ref: ""
                }
            ),
            Err(OwnerReadError::Denied)
        ));
    }

    #[test]
    fn admitted_cursor_keeps_exact_owner_and_request_scope() {
        let connection = Connection::open_in_memory().unwrap();
        connection
            .execute_batch(include_str!("../tests/fixtures/read_cursor.sql"))
            .unwrap();
        let store = ReadStore { connection };
        let a = AdmittedOwner::from_admission("owner-a").unwrap();
        let b = AdmittedOwner::from_admission("owner-b").unwrap();
        let request = || OwnerReadRequest::Cursor {
            conversation_id: "old",
            message_id: "target",
        };
        for (owner, rowid) in [(&a, 11), (&b, 21)] {
            let admission = CursorOnly {
                owner,
                enabled: true,
            };
            assert!(
                matches!(execute_owner_read(&store, &admission, request()), Ok(OwnerReadResponse::Cursor(Some(row))) if row.rowid == rowid)
            );
            assert!(matches!(
                execute_owner_read(
                    &store,
                    &admission,
                    OwnerReadRequest::Cursor {
                        conversation_id: "old",
                        message_id: "nonexistent"
                    }
                ),
                Ok(OwnerReadResponse::Cursor(None))
            ));
            assert!(matches!(
                execute_owner_read(
                    &store,
                    &admission,
                    OwnerReadRequest::Cursor {
                        conversation_id: "canonical",
                        message_id: "target"
                    }
                ),
                Err(OwnerReadError::Denied)
            ));
        }
    }
}
