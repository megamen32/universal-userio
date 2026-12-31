//! Private fixed legacy native SMS cursor read and history call. The exact
//! same verified configured owner/default account/client is retained. No
//! caller cursor, cursor write, message sink, ACK or active route.
use super::{
    BoundConfiguredSmsHistoryClient, CheckedConfiguredSmsProvider, SmsConfigSelectionError,
};
use userio_core::sms_gateway_timestamp::VerifiedNaiveTimezone;
use userio_core::sms_native_history::{HistoryCursor, HistoryPage};
use userio_provider_http::sms_inbound::SmsHttpError;

const FIXED_CURSOR_QUERY: &str = "
    SELECT user_id,key,value FROM main.user_preferences
    WHERE user_id=?1 COLLATE BINARY AND key='source_cursor:sms-native-history:sms' COLLATE BINARY
    LIMIT 2";

#[derive(Debug, Eq, PartialEq)]
pub(crate) enum ConfiguredSmsHistoryError {
    Proof(SmsConfigSelectionError),
    CursorUnavailable,
    CursorMalformed,
    CursorChanged,
    Provider(SmsHttpError),
}

struct ObservedCursor {
    raw: Option<String>,
    cursor: HistoryCursor,
}

fn observe_cursor(
    proof: &CheckedConfiguredSmsProvider<'_, '_, '_>,
) -> Result<ObservedCursor, ConfiguredSmsHistoryError> {
    use ConfiguredSmsHistoryError::*;
    // Existing verified owner receipt and same-store preference metadata,
    // not a request path or raw owner/cursor. The actual read-capability
    // observer also checks this main preference table's exact metadata.
    let enrollment = proof.enrollment;
    let owner = enrollment
        .owner
        .current_identity(enrollment.store)
        .map_err(|error| {
            Proof(SmsConfigSelectionError::Enrollment(
                super::super::SmsEnrollmentObservationError::Owner(error),
            ))
        })?;
    proof.check_read_capability().map_err(Proof)?;
    let mut statement = enrollment
        .store
        .connection
        .prepare(FIXED_CURSOR_QUERY)
        .map_err(|_| CursorUnavailable)?;
    let mut rows = statement
        .query([owner.user_id()])
        .map_err(|_| CursorUnavailable)?;
    let raw = match rows.next().map_err(|_| CursorUnavailable)? {
        None => None,
        Some(row) => {
            let uid: String = row.get(0).map_err(|_| CursorMalformed)?;
            let key: String = row.get(1).map_err(|_| CursorMalformed)?;
            let value: String = row.get(2).map_err(|_| CursorMalformed)?;
            if uid != owner.user_id() || key != "source_cursor:sms-native-history:sms" {
                return Err(CursorMalformed);
            }
            Some(value)
        }
    };
    if rows.next().map_err(|_| CursorUnavailable)?.is_some() {
        return Err(CursorMalformed);
    }
    let cursor = HistoryCursor::from_existing_json(raw.as_deref()).map_err(|_| CursorMalformed)?;
    Ok(ObservedCursor { raw, cursor })
}

/// Opaque captured page tied to the exact retained bound client/owner/account
/// and observed cursor. No content getter, sink, cursor update or ACK.
pub(crate) struct ObservedBoundSmsHistoryPage<'read, 'a, 'owner, 'store> {
    binding: &'read BoundConfiguredSmsHistoryClient<'a, 'owner, 'store>,
    cursor: ObservedCursor,
    page: HistoryPage,
}

impl<'a, 'owner, 'store> BoundConfiguredSmsHistoryClient<'a, 'owner, 'store> {
    fn recheck_history_proof(&self) -> Result<(), ConfiguredSmsHistoryError> {
        self.proof
            .recheck()
            .map_err(ConfiguredSmsHistoryError::Proof)?;
        self.proof
            .check_read_capability()
            .map_err(ConfiguredSmsHistoryError::Proof)
    }

    /// The one actual fixed read source. Before and after the provider-only
    /// read, recheck current owner/default account/config and capability and
    /// the identical stored cursor. A changed cursor or unavailable proof
    /// discards the response. No sink or durable progress is performed.
    pub(crate) fn read_current_history<'read>(
        &'read mut self,
        timezone: Option<&dyn VerifiedNaiveTimezone>,
    ) -> Result<ObservedBoundSmsHistoryPage<'read, 'a, 'owner, 'store>, ConfiguredSmsHistoryError>
    {
        self.recheck_history_proof()?;
        let observed = observe_cursor(&self.proof)?;
        self.recheck_history_proof()?;
        if observe_cursor(&self.proof)?.raw != observed.raw {
            return Err(ConfiguredSmsHistoryError::CursorChanged);
        }
        let page = self
            .client
            .read_native_history(&observed.cursor, timezone)
            .map_err(ConfiguredSmsHistoryError::Provider)?;
        self.recheck_history_proof()?;
        if observe_cursor(&self.proof)?.raw != observed.raw {
            return Err(ConfiguredSmsHistoryError::CursorChanged);
        }
        Ok(ObservedBoundSmsHistoryPage {
            binding: self,
            cursor: observed,
            page,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::super::super::LegacyOwnerSelection;
    use super::super::select_checked_gateway;
    use super::*;
    use crate::{configured_auth_match::configured_service_match, ReadStore};
    use rusqlite::Connection;
    use std::ffi::OsString;
    #[test]
    fn exact_owner_fixed_cursor_and_known_absence_fictional_only() {
        let connection = Connection::open_in_memory().unwrap();
        connection.execute_batch("CREATE TABLE users(id TEXT,username TEXT,role TEXT,created_at REAL);
            CREATE TABLE settings(key TEXT,value TEXT);
            CREATE TABLE legacy_default_account_enrollments(user_id TEXT,provider TEXT);
            CREATE TABLE provider_accounts(user_id TEXT,id TEXT,provider TEXT,can_read INTEGER,can_reply INTEGER,enabled INTEGER,credential_ref TEXT);
            CREATE TABLE user_preferences(user_id TEXT NOT NULL,key TEXT NOT NULL,value TEXT NOT NULL,updated_at REAL NOT NULL,PRIMARY KEY(user_id,key));
            INSERT INTO users VALUES('fictional-owner','fixture-display','owner',1);
            INSERT INTO settings VALUES('service_owner_user_id','fictional-owner');
            INSERT INTO legacy_default_account_enrollments VALUES('fictional-owner','sms');
            INSERT INTO provider_accounts VALUES('fictional-owner','sms','sms',1,1,1,'sms-native:default');
            INSERT INTO user_preferences VALUES('other','source_cursor:sms-native-history:sms','malformed',0);
            INSERT INTO user_preferences VALUES('fictional-owner','source_cursor:other','malformed',0);
            PRAGMA query_only=ON;").unwrap();
        let store = ReadStore { connection };
        let matched = configured_service_match("Bearer fictional-sms", "fictional-sms")
            .unwrap()
            .unwrap();
        let owner = store.observe_configured_owner(matched).unwrap();
        let enrollment = owner
            .observe_selected_sms_default(&store, LegacyOwnerSelection::Default)
            .unwrap();
        let config = select_checked_gateway(|name| {
            Some(OsString::from(match name {
                "USERIO_SMS_GATEWAY_URL" => "https://fixture.invalid/sms",
                "USERIO_SMS_GATEWAY_TOKEN" => "fictional",
                _ => panic!("unexpected source"),
            }))
        })
        .ok()
        .unwrap();
        let proof = CheckedConfiguredSmsProvider {
            enrollment: &enrollment,
            config,
        };
        let initial = observe_cursor(&proof).unwrap();
        assert!(initial.raw.is_none());
        assert_eq!(
            initial.cursor.request().relative_path(),
            "/v1/history?after_id=0&snapshot_id=0&limit=100"
        );
        store.connection.execute_batch("PRAGMA query_only=OFF; INSERT INTO user_preferences VALUES('fictional-owner','source_cursor:sms-native-history:sms','{\"after_id\":22,\"snapshot_id\":0,\"initialized\":true,\"pending_ids\":[21]}',0); PRAGMA query_only=ON;").unwrap();
        let next = observe_cursor(&proof).unwrap();
        assert_ne!(initial.raw, next.raw);
        assert_eq!(
            next.cursor.request().relative_path(),
            "/v1/history?after_id=22&snapshot_id=0&limit=100&pending_ids=21"
        );
        store.connection.execute_batch("PRAGMA query_only=OFF; UPDATE user_preferences SET value='malformed' WHERE user_id='fictional-owner' AND key='source_cursor:sms-native-history:sms'; PRAGMA query_only=ON;").unwrap();
        assert!(matches!(
            observe_cursor(&proof),
            Err(ConfiguredSmsHistoryError::CursorMalformed)
        ));
    }
}

#[path = "configured_sms_worker_step.rs"]
mod worker_step;
