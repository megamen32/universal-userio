//! Internal composition of the existing owner-wide GET /v1/accounts.
//! The real principal/account metadata adapter remains mandatory. This reads
//! no credential column, does not classify credentials, and cannot grant
//! capability, invoke a provider, or expose a route without the caller.
use super::OwnerGetReply;
use crate::{AdmittedOwner, ReadStore};
use rusqlite::params;
use serde_json::{json, Value};

#[path = "owner_account_classifier.rs"]
pub(crate) mod owner_account_classifier;
#[path = "owner_account_public_facts.rs"]
pub(crate) mod owner_account_public_facts;
// Private existing registered Matrix category observation, not permission.
#[path = "registered_matrix_account.rs"]
#[allow(dead_code)]
pub(crate) mod registered_matrix_account;
#[path = "registered_native_sms_account.rs"]
#[allow(dead_code)]
pub(crate) mod registered_native_sms_account;
// Configured Telegram account read facts; separate from actual registry entry.
#[path = "configured_telegram_account_read.rs"]
#[allow(dead_code)]
pub(crate) mod configured_telegram_account_read;

/// Existing owner-session admission and capability mask, not a credential.
/// The legacy endpoint returns visible account metadata even when read is
/// disabled; its capability list is then filtered rather than granting read.
/// Delegated/legacy principal classification remains outside this adapter.
pub(crate) struct AccountRouteAdmission<'a> {
    pub(crate) owner: &'a AdmittedOwner<'a>,
    pub(crate) read: bool,
    pub(crate) send: bool,
    pub(crate) download: bool,
    pub(crate) read_only: bool,
}

#[derive(Debug)]
pub(crate) struct PublicAccountRow {
    pub(crate) id: String,
    pub(crate) provider: String,
    pub(crate) display_name: String,
    pub(crate) can_read: bool,
    pub(crate) can_reply: bool,
    pub(crate) enabled: bool,
}

#[derive(Debug)]
pub(crate) enum DisconnectReason {
    Allowed,
    SmsAgent,
    ServerManaged,
    NotConfigured,
}
impl DisconnectReason {
    fn text(&self) -> &'static str {
        match self {
            Self::Allowed => "",
            Self::SmsAgent => "Отключите телефон в приложении SMS Agent",
            Self::ServerManaged => "Общее подключение, управляемое сервером",
            Self::NotConfigured => "Для этого типа подключения безопасное отключение не настроено",
        }
    }
}

#[derive(Debug)]
pub(crate) enum SmsTransport {
    Native,
    Apk,
    Unconfigured,
}
impl SmsTransport {
    fn text(&self) -> &'static str {
        match self {
            Self::Native => "native",
            Self::Apk => "apk",
            Self::Unconfigured => "unconfigured",
        }
    }
}

/// Correlated public-only metadata derived by the existing trusted account
/// projection adapter. No raw credential reference or generic JSON is allowed.
#[derive(Debug)]
pub(crate) struct PublicAccountMetadata {
    pub(crate) owner: String,
    pub(crate) id: String,
    pub(crate) provider: String,
    pub(crate) source: String,
    pub(crate) disconnect: DisconnectReason,
    pub(crate) sms_transport: Option<SmsTransport>,
}

#[derive(Debug)]
pub(crate) struct AccountProjectionError;

fn valid_source(row: &PublicAccountRow, source: &str) -> bool {
    if row.provider == "gmail" {
        // The authoritative adapter applies the existing alias classification
        // locally; this layer never receives the raw credential reference.
        return source == "gmail"
            || source
                .strip_prefix("gmail:")
                .is_some_and(|alias| !alias.is_empty());
    }
    if matches!(row.provider.as_str(), "matrix" | "email" | "chatgpt")
        && row.id.starts_with(&format!("{}:", row.provider))
    {
        return source == row.id;
    }
    source == row.provider
}

fn public_rows(
    store: &ReadStore,
    owner: &AdmittedOwner<'_>,
) -> rusqlite::Result<Vec<PublicAccountRow>> {
    let mut statement = store.connection.prepare(
        "SELECT id,provider,display_name,can_read,can_reply,enabled
         FROM provider_accounts WHERE user_id=?1 ORDER BY id",
    )?;
    let rows = statement.query_map(params![owner.user_id()], |row| {
        Ok(PublicAccountRow {
            id: row.get(0)?,
            provider: row.get(1)?,
            display_name: row.get(2)?,
            can_read: row.get::<_, i64>(3)? != 0,
            can_reply: row.get::<_, i64>(4)? != 0,
            enabled: row.get::<_, i64>(5)? != 0,
        })
    })?;
    rows.collect()
}

pub(crate) fn unavailable() -> OwnerGetReply {
    OwnerGetReply::Handled {
        status: 500,
        body: json!({"error":"account list unavailable"}),
    }
}

pub(crate) fn account_projection(
    store: &ReadStore,
    access: AccountRouteAdmission<'_>,
    complete: impl FnOnce(
        &AdmittedOwner<'_>,
        &[PublicAccountRow],
    ) -> Result<Vec<PublicAccountMetadata>, AccountProjectionError>,
) -> OwnerGetReply {
    let rows = match public_rows(store, access.owner) {
        Ok(rows) => rows,
        Err(_) => return unavailable(),
    };
    let metadata = match complete(access.owner, &rows) {
        Ok(metadata) => metadata,
        Err(_) => return unavailable(),
    };
    if rows.len() != metadata.len()
        || rows.iter().zip(&metadata).any(|(row, meta)| {
            row.id.is_empty()
                || row.provider.is_empty()
                || meta.owner != access.owner.user_id()
                || meta.id != row.id
                || meta.provider != row.provider
                || !valid_source(row, &meta.source)
                || (meta.sms_transport.is_some() != (row.provider == "sms"))
        })
    {
        return unavailable();
    }

    let mut accounts = Vec::with_capacity(rows.len());
    for (row, meta) in rows.into_iter().zip(metadata) {
        // Exact Python GET /v1/accounts condition. Other providers use the
        // historical source-wide timestamp of this same admitted owner.
        let ref_for_freshness = if matches!(row.provider.as_str(), "telegram" | "sms" | "phone") {
            row.id.as_str()
        } else {
            ""
        };
        let latest = match store.latest_message_at(access.owner, &meta.source, ref_for_freshness) {
            Ok(latest) if latest.is_none_or(f64::is_finite) => latest,
            _ => return unavailable(),
        };
        let capabilities = owner_account_classifier::public_capabilities(&row, &access);
        let reason = meta.disconnect.text();
        let mut account = json!({
            "id":row.id, "provider":row.provider, "display_name":row.display_name,
            "capabilities":capabilities, "enabled":row.enabled,
            "source":meta.source, "last_message_at":latest,
            "can_disconnect":reason.is_empty(), "disconnect_reason":reason,
        });
        if let Some(transport) = meta.sms_transport {
            account["transport"] = Value::String(transport.text().into());
        }
        accounts.push(account);
    }
    OwnerGetReply::Handled {
        status: 200,
        body: json!({"accounts":accounts}),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::conversations::ConversationListRow;
    use crate::owner_read_router::{
        route_owner_get, ConversationListEffects, ListEffectError, ListRowEnrichment,
        OwnerGetAdmission,
    };
    use crate::owner_read_service::{OwnerReadAdmission, OwnerReadError, OwnerReadRequest};
    use crate::phone_history_handler::{
        PhoneAudioOutput, PhoneHistoryEffectError, PhoneHistoryEffects,
    };
    use rusqlite::Connection;
    use std::cell::Cell;

    fn error(status: u16, reason: &str) -> OwnerGetReply {
        OwnerGetReply::Handled {
            status,
            body: json!({"error":reason}),
        }
    }

    struct NoEffects {
        phone_calls: Cell<u32>,
    }
    impl ConversationListEffects for NoEffects {
        fn complete_list(
            &self,
            _: &AdmittedOwner<'_>,
            _: &[ConversationListRow],
        ) -> Result<Vec<ListRowEnrichment>, ListEffectError> {
            panic!("account route cannot call the conversation list effect")
        }
    }
    impl PhoneHistoryEffects for NoEffects {
        fn complete_conversation_and_audio(
            &self,
            _: &AdmittedOwner<'_>,
            _: &str,
            _: &[Value],
        ) -> Result<Vec<PhoneAudioOutput>, PhoneHistoryEffectError> {
            self.phone_calls.set(self.phone_calls.get() + 1);
            panic!("account route cannot call the phone effect")
        }
    }

    struct DefaultGate;
    impl<'a> OwnerReadAdmission<'a> for DefaultGate {
        fn admit_owner_read(
            &self,
            _: &OwnerReadRequest<'_>,
        ) -> Result<&'a AdmittedOwner<'a>, OwnerReadError> {
            Err(OwnerReadError::Denied)
        }
    }
    impl<'a> OwnerGetAdmission<'a> for DefaultGate {
        fn admit_conversation_list(
            &self,
            _: &[(&str, &str)],
        ) -> Result<&'a AdmittedOwner<'a>, OwnerReadError> {
            Err(OwnerReadError::Denied)
        }
        fn admit_phone_route(
            &self,
            _: &str,
            _: &[(&str, &str)],
        ) -> Result<&'a AdmittedOwner<'a>, OwnerReadError> {
            Err(OwnerReadError::Denied)
        }
    }

    struct AccountsGate<'a> {
        owner: &'a AdmittedOwner<'a>,
        admitted: bool,
        read: bool,
        send: bool,
        download: bool,
        read_only: bool,
    }

    impl<'a> OwnerReadAdmission<'a> for AccountsGate<'a> {
        fn admit_owner_read(
            &self,
            _: &OwnerReadRequest<'_>,
        ) -> Result<&'a AdmittedOwner<'a>, OwnerReadError> {
            Err(OwnerReadError::Denied)
        }
    }

    impl<'a> OwnerGetAdmission<'a> for AccountsGate<'a> {
        fn admit_accounts_route(
            &self,
            _: &[(&str, &str)],
        ) -> Result<AccountRouteAdmission<'a>, OwnerReadError> {
            if !self.admitted {
                return Err(OwnerReadError::Denied);
            }
            Ok(AccountRouteAdmission {
                owner: self.owner,
                read: self.read,
                send: self.send,
                download: self.download,
                read_only: self.read_only,
            })
        }
        fn admit_conversation_list(
            &self,
            _: &[(&str, &str)],
        ) -> Result<&'a AdmittedOwner<'a>, OwnerReadError> {
            Err(OwnerReadError::Denied)
        }
        fn admit_phone_route(
            &self,
            _: &str,
            _: &[(&str, &str)],
        ) -> Result<&'a AdmittedOwner<'a>, OwnerReadError> {
            Err(OwnerReadError::Denied)
        }
    }

    struct AccountsEffects {
        calls: Cell<u32>,
        mismatch: bool,
    }
    impl ConversationListEffects for AccountsEffects {
        fn complete_list(
            &self,
            _: &AdmittedOwner<'_>,
            _: &[ConversationListRow],
        ) -> Result<Vec<ListRowEnrichment>, ListEffectError> {
            panic!("account route cannot call the conversation list effect")
        }
        fn complete_accounts(
            &self,
            owner: &AdmittedOwner<'_>,
            rows: &[PublicAccountRow],
        ) -> Result<Vec<PublicAccountMetadata>, AccountProjectionError> {
            self.calls.set(self.calls.get() + 1);
            assert_eq!(owner.user_id(), "fixture-a");
            // Only synthetic public metadata; this adapter never reads or
            // receives the underlying credential field or the message store.
            rows.iter()
                .map(|row| {
                    let (source, disconnect, sms_transport) = match row.id.as_str() {
                        "gmail-alias" => ("gmail:alias", DisconnectReason::Allowed, None),
                        "sms:fixture" => (
                            "sms",
                            DisconnectReason::ServerManaged,
                            Some(SmsTransport::Native),
                        ),
                        "telegram:a" => ("telegram", DisconnectReason::Allowed, None),
                        "telegram:b" => ("telegram", DisconnectReason::NotConfigured, None),
                        _ => return Err(AccountProjectionError),
                    };
                    Ok(PublicAccountMetadata {
                        owner: if self.mismatch {
                            "fixture-b".into()
                        } else {
                            owner.user_id().into()
                        },
                        id: row.id.clone(),
                        provider: row.provider.clone(),
                        source: source.into(),
                        disconnect,
                        sms_transport,
                    })
                })
                .collect()
        }
    }

    #[test]
    fn exact_owner_accounts_route_matches_existing_python_projection() {
        let connection = Connection::open_in_memory().unwrap();
        connection
            .execute_batch(include_str!("../tests/fixtures/owner_accounts.sql"))
            .unwrap();
        connection.execute_batch("PRAGMA query_only=ON;").unwrap();
        let store = ReadStore { connection };
        let owner = AdmittedOwner::from_admission("fixture-a").unwrap();
        let provider = AccountsEffects {
            calls: Cell::new(0),
            mismatch: false,
        };
        let phone = NoEffects {
            phone_calls: Cell::new(0),
        };
        let cases: Value =
            serde_json::from_str(include_str!("../tests/fixtures/owner_accounts.json")).unwrap();
        for case in cases.as_array().unwrap() {
            let gate = AccountsGate {
                owner: &owner,
                admitted: true,
                read: case["caps"]["read"].as_bool().unwrap(),
                send: case["caps"]["send"].as_bool().unwrap(),
                download: case["caps"]["download"].as_bool().unwrap(),
                read_only: case["read_only"].as_bool().unwrap(),
            };
            let reply =
                route_owner_get(&store, &gate, &provider, &phone, "GET", "/v1/accounts", &[]);
            assert_eq!(
                reply,
                OwnerGetReply::Handled {
                    status: 200,
                    body: case["body"].clone()
                },
                "{}",
                case["id"]
            );
        }
        assert_eq!(provider.calls.get(), 3);
        assert_eq!(phone.phone_calls.get(), 0);
        let yes = AccountsGate {
            owner: &owner,
            admitted: true,
            read: true,
            send: true,
            download: true,
            read_only: false,
        };
        let no = AccountsGate {
            admitted: false,
            ..yes
        };
        let blank = ReadStore {
            connection: Connection::open_in_memory().unwrap(),
        };
        assert_eq!(
            route_owner_get(&blank, &no, &provider, &phone, "GET", "/v1/accounts", &[]),
            error(403, "forbidden")
        );
        assert_eq!(
            route_owner_get(&blank, &yes, &provider, &phone, "GET", "/v1/accounts", &[]),
            unavailable()
        );
        assert_eq!(
            route_owner_get(&store, &yes, &provider, &phone, "POST", "/v1/accounts", &[]),
            OwnerGetReply::Unhandled
        );
        assert_eq!(
            route_owner_get(
                &store,
                &yes,
                &provider,
                &phone,
                "GET",
                "/v1/accounts/extra",
                &[]
            ),
            OwnerGetReply::Unhandled
        );
        assert_eq!(provider.calls.get(), 3);
        let corrupt = AccountsEffects {
            calls: Cell::new(0),
            mismatch: true,
        };
        assert_eq!(
            route_owner_get(&store, &yes, &corrupt, &phone, "GET", "/v1/accounts", &[]),
            unavailable()
        );
        assert_eq!(corrupt.calls.get(), 1);
        // Existing list-only implementations do not acquire a new account
        // capability implicitly: default gate+effect remain fail closed.
        let old_gate = DefaultGate;
        assert_eq!(
            route_owner_get(
                &store,
                &old_gate,
                &phone,
                &phone,
                "GET",
                "/v1/accounts",
                &[]
            ),
            error(403, "forbidden")
        );
        assert_eq!(
            route_owner_get(&store, &yes, &phone, &phone, "GET", "/v1/accounts", &[]),
            unavailable()
        );
    }
}
