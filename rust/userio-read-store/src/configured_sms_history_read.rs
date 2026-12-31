//! Private fixed legacy native SMS cursor read and history call. The exact
//! same verified configured owner/default account/client is retained. No
//! caller cursor or ACK. Ordinary selected incoming pages have an actual
//! retained-writer sink; outgoing original receipt candidates are not send grants.
use super::{
    BoundConfiguredSmsHistoryClient, CheckedConfiguredSmsProvider, SmsConfigSelectionError,
};
use crate::{ReadStore,configured_owner_principal::{VerifiedConfiguredOwner,
    configured_inbound_write::{account_current,InboundWriteError,InboundMessageRow,SelectedIngressAccount,
        page::{CompleteTextIngressRow,SelectedPageCursor,stage_complete_text_page}},
    configured_connected_poll_source::{ConnectedSlotRunReceipt,ConnectedSlotRunFailure,ConnectedSlotRunFailureReason}}};
use rusqlite::{Connection,TransactionBehavior};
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
        self.proof.check_read_capability().map_err(ConfiguredSmsHistoryError::Proof)?;
        let enrollment=self.proof.enrollment;
        let facts=enrollment.owner.current_identity(enrollment.store).map_err(|error|
            ConfiguredSmsHistoryError::Proof(SmsConfigSelectionError::Enrollment(super::super::SmsEnrollmentObservationError::Owner(error))))?;
        account_current(&enrollment.store.connection,facts.user_id(),SelectedIngressAccount::Sms)
            .map_err(|_|ConfiguredSmsHistoryError::CursorUnavailable)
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

/// Actual selected default native SMS source and same retained primary
/// writer. No caller-supplied cursor or inferred gateway receipt. Unsupported
/// unsupported classes stop before any durable effect.
pub(crate) fn run_selected_sms_history(
    store:&ReadStore,owner:&VerifiedConfiguredOwner<'_>,writer:&mut Connection,
    timezone:Option<&dyn VerifiedNaiveTimezone>,
)->Result<ConnectedSlotRunReceipt,ConnectedSlotRunFailure>{
    use ConnectedSlotRunFailureReason::*;
    let mut result=ConnectedSlotRunReceipt::default();
    let fail=|reason|ConnectedSlotRunReceipt::default().failure(reason);
    let enrollment=owner.observe_configured_sms_default(store).map_err(|_|fail(SourceUnavailable))?;
    let proof=enrollment.prepare_current_process_sms_provider_config().map_err(|_|fail(SourceUnavailable))?;
    let mut binding=proof.bind_current_process_history_client().map_err(|_|fail(SourceUnavailable))?;
    let facts=owner.current_identity(store).map_err(|_|fail(CustodyChanged))?;
    if owner.observe_current_writer_identity(writer).map_err(|_|fail(CustodyChanged))?!=*facts {
        return Err(fail(CustodyChanged));
    }
    account_current(writer,facts.user_id(),SelectedIngressAccount::Sms).map_err(|_|fail(CustodyChanged))?;
    let observed=binding.read_current_history(timezone).map_err(|_|fail(ObservationFailed))?;
    let selected=observed.page.ordinary_selection(observed.cursor.raw.as_deref()).map_err(|_|fail(UnsupportedObservation))?;
    let rows:Vec<_>=selected.rows.iter().map(|row|CompleteTextIngressRow {
        message:InboundMessageRow{message_id:row.message_id,peer_id:row.sender,sender:row.sender,body:row.body,
            direction:row.direction,received_at:row.received_at,sender_is_bot:false,edited_at:None,
            provider_read:row.provider_read,provider_reply_to:"",provider_thread_id:"",reconciliation:row.reconciliation,
            attachments_present:false},
        sender_name:"",conversation_title:"",conversation_kind:"direct",attachments:&[],
    }).collect();
    if rows.is_empty(){result.empty_pages=1;}
    let mut tx=writer.transaction_with_behavior(TransactionBehavior::Immediate).map_err(|_|fail(IngressUnavailable))?;
    let mut custody_changed=false;
    let staged=stage_complete_text_page(&mut tx,store,owner,SelectedIngressAccount::Sms,&rows,
        SelectedPageCursor::Sms{prior:observed.cursor.raw.as_deref(),page:&observed.page},
        |db|{
            if observed.binding.recheck_history_proof().is_err() ||
                observe_cursor(&observed.binding.proof).ok().map(|cursor|cursor.raw)!=Some(observed.cursor.raw.clone()) ||
                account_current(db,facts.user_id(),SelectedIngressAccount::Sms).is_err(){
                custody_changed=true;
                return Err(InboundWriteError::Scope);
            }
            Ok(())
        });
    let staged=match staged{
        Ok(staged)=>staged,
        Err(_)=>{
            tx.rollback().map_err(|_|fail(CommitOrReadbackFailed))?;
            return Err(fail(if custody_changed{CustodyChanged}else{IngressUnavailable}));
        }
    };
    tx.commit().map_err(|_|fail(CommitOrReadbackFailed))?;
    let durable=staged.verify_committed(writer,store,owner,SelectedIngressAccount::Sms,|db|{
        observed.binding.recheck_history_proof().map_err(|_|InboundWriteError::Readback)?;
        account_current(db,facts.user_id(),SelectedIngressAccount::Sms).map_err(|_|InboundWriteError::Readback)?;
        if observe_cursor(&observed.binding.proof).map_err(|_|InboundWriteError::Readback)?.raw.as_deref()!=Some(selected.cursor.as_str()){
            return Err(InboundWriteError::Readback);
        }
        Ok(())
    }).map_err(|_|fail(CommitOrReadbackFailed))?;
    result.record_durable(durable);
    Ok(result)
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
