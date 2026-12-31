//! Same-store configured Gmail expected mailbox identity and the existing
//! fixed native process/decoder specification. Separate protected account
//! file/TOML custody and exact child config consumption remain unproved.
//! No NativeHimalayaRead binding, invocation, raw identity export or sink.
use super::{ConfiguredGmailRegistration, ConfiguredGmailRegistrationError};
use crate::himalaya_read_process::ConfiguredHimalayaProcess;
use rusqlite::params;
use userio_core::native_himalaya_sender::{canonical_sender_address, CanonicalHimalayaDecoder};

const EXPECTED_MAILBOX_QUERY: &str = "
    SELECT user_id,id,display_name FROM main.provider_accounts
    WHERE user_id=?1 COLLATE BINARY AND id=?2 COLLATE BINARY
      AND provider='gmail' COLLATE BINARY AND enabled=1 AND can_read=1
      AND typeof(credential_ref)='text' AND credential_ref=('himalaya:'||?3) COLLATE BINARY
    LIMIT 2";

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum GmailReaderSpecError {
    Registration(ConfiguredGmailRegistrationError),
    ReadUnavailable,
    MissingExpectedIdentity,
    AmbiguousExpectedIdentity,
    InvalidExpectedIdentity,
    StoreUnavailable,
    Changed,
    ProtectedMailboxUnavailable,
    ProtectedMailboxMismatch,
    PollCursorUnavailable,
}

fn expected_address(
    registration: &ConfiguredGmailRegistration<'_, '_>,
) -> Result<String, GmailReaderSpecError> {
    use GmailReaderSpecError::*;
    registration
        .recheck_same_registration()
        .map_err(Registration)?;
    let owner = registration
        .owner
        .current_identity(registration.store)
        .map_err(|error| Registration(ConfiguredGmailRegistrationError::Owner(error)))?;
    let capability = registration
        .store
        .observe_configured_capabilities(registration.owner)
        .map_err(|_| ReadUnavailable)?;
    if !capability
        .current_values()
        .map_err(|_| ReadUnavailable)?
        .read()
    {
        return Err(ReadUnavailable);
    }
    let mut statement = registration
        .store
        .connection
        .prepare(EXPECTED_MAILBOX_QUERY)
        .map_err(|_| StoreUnavailable)?;
    let mut rows = statement
        .query(params![
            owner.user_id(),
            registration.account_id.as_str(),
            registration.alias.as_str()
        ])
        .map_err(|_| StoreUnavailable)?;
    let Some(row) = rows.next().map_err(|_| StoreUnavailable)? else {
        return Err(MissingExpectedIdentity);
    };
    let uid: String = row.get(0).map_err(|_| InvalidExpectedIdentity)?;
    let id: String = row.get(1).map_err(|_| InvalidExpectedIdentity)?;
    let display: String = row.get(2).map_err(|_| InvalidExpectedIdentity)?;
    if rows.next().map_err(|_| StoreUnavailable)?.is_some() {
        return Err(AmbiguousExpectedIdentity);
    }
    if uid != owner.user_id() || id != registration.account_id {
        return Err(Changed);
    }
    // The legacy runtime compares parseaddr(display_name)[1] with the
    // selected Himalaya mailbox address. Retain the expected side privately;
    // unsupported canonical address forms refuse, never infer from account id.
    let address = canonical_sender_address(&display)
        .map_err(|_| InvalidExpectedIdentity)?
        .ok_or(InvalidExpectedIdentity)?;
    registration
        .recheck_same_registration()
        .map_err(Registration)?;
    if !capability
        .current_values()
        .map_err(|_| ReadUnavailable)?
        .read()
    {
        return Err(ReadUnavailable);
    }
    Ok(address)
}

#[cfg(not(all(target_os = "linux", feature = "gmail-mailbox-config")))]
struct MissingProtectedMailboxSource;
#[cfg(all(target_os = "linux", feature = "gmail-mailbox-config"))]
#[path = "configured_gmail_protected_source.rs"]
mod protected_source;
struct MissingExactChildConfiguration;
struct MissingIngressSink;

pub(crate) struct PreparedConfiguredGmailReader<'a, 'owner, 'store> {
    registry: &'a ConfiguredGmailRegistration<'owner, 'store>,
    expected_address: String,
    process: ConfiguredHimalayaProcess,
    decoder: CanonicalHimalayaDecoder,
    #[cfg(not(all(target_os = "linux", feature = "gmail-mailbox-config")))]
    mailbox: MissingProtectedMailboxSource,
    #[cfg(all(target_os = "linux", feature = "gmail-mailbox-config"))]
    mailbox: Option<protected_source::ProtectedMailboxSource>,
    child_config: MissingExactChildConfiguration,
    sink: MissingIngressSink,
}
impl<'owner, 'store> ConfiguredGmailRegistration<'owner, 'store> {
    pub(crate) fn prepare_fixed_reader_spec<'a>(
        &'a self,
    ) -> Result<PreparedConfiguredGmailReader<'a, 'owner, 'store>, GmailReaderSpecError> {
        let address = expected_address(self)?;
        // Existing fixed executable is owned by ConfiguredHimalayaProcess;
        // the alias is the exact current registered category, mailbox Inbox
        // is the maintained legacy reader default. No caller executable.
        let process = ConfiguredHimalayaProcess::from_existing_config(self.alias.as_str(), "Inbox")
            .map_err(|_| GmailReaderSpecError::InvalidExpectedIdentity)?;
        let decoder = CanonicalHimalayaDecoder::default();
        if expected_address(self)? != address {
            return Err(GmailReaderSpecError::Changed);
        }
        Ok(PreparedConfiguredGmailReader {
            registry: self,
            expected_address: address,
            process,
            decoder,
            #[cfg(not(all(target_os = "linux", feature = "gmail-mailbox-config")))]
            mailbox: MissingProtectedMailboxSource,
            #[cfg(all(target_os = "linux", feature = "gmail-mailbox-config"))]
            mailbox: None,
            child_config: MissingExactChildConfiguration,
            sink: MissingIngressSink,
        })
    }
}
impl PreparedConfiguredGmailReader<'_, '_, '_> {
    pub(crate) fn recheck(&self) -> Result<(), GmailReaderSpecError> {
        if expected_address(self.registry)? != self.expected_address {
            return Err(GmailReaderSpecError::Changed);
        }
        #[cfg(all(target_os = "linux", feature = "gmail-mailbox-config"))]
        if let Some(mailbox) = &self.mailbox {
            mailbox.recheck(&self.expected_address)?;
            if expected_address(self.registry)? != self.expected_address {
                return Err(GmailReaderSpecError::Changed);
            }
        }
        Ok(())
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::{configured_auth_match::configured_service_match, ReadStore};
    use rusqlite::Connection;
    use userio_core::gmail_role_aliases::parse_alias_file;
    #[test]
    fn exact_retained_same_store_expected_identity_without_reader_binding() {
        let connection = Connection::open_in_memory().unwrap();
        connection.execute_batch("CREATE TABLE users(id TEXT,username TEXT,role TEXT);CREATE TABLE settings(key TEXT,value TEXT);
            CREATE TABLE provider_accounts(user_id TEXT,id TEXT,provider TEXT,display_name TEXT,can_read INTEGER,enabled INTEGER,credential_ref TEXT);
            CREATE TABLE user_preferences(user_id TEXT NOT NULL,key TEXT NOT NULL,value TEXT NOT NULL,updated_at REAL NOT NULL,PRIMARY KEY(user_id,key));
            INSERT INTO users VALUES('fictional-owner','fixture-display','owner');
            INSERT INTO settings VALUES('service_owner_user_id','fictional-owner');
            INSERT INTO provider_accounts VALUES('fictional-owner','account','gmail','Fixture <fixture@example.invalid>',1,1,'himalaya:fixture');
            PRAGMA query_only=ON;").unwrap();
        let store = ReadStore { connection };
        let verified = store
            .observe_configured_owner(
                configured_service_match("Bearer fictional-gmail", "fictional-gmail")
                    .unwrap()
                    .unwrap(),
            )
            .unwrap();
        let aliases = parse_alias_file(b"fixture").ok().unwrap();
        let registration = verified
            .observe_configured_gmail_registration(&store, &aliases.ordered()[0])
            .ok()
            .unwrap();
        let prepared = registration.prepare_fixed_reader_spec().ok().unwrap();
        assert_eq!(prepared.expected_address, "fixture@example.invalid");
        assert!(prepared.recheck().is_ok());
        store.connection.execute_batch("PRAGMA query_only=OFF; UPDATE provider_accounts SET display_name='other@example.invalid'; PRAGMA query_only=ON;").unwrap();
        assert!(matches!(
            prepared.recheck(),
            Err(GmailReaderSpecError::Changed)
        ));
        store.connection.execute_batch("PRAGMA query_only=OFF; INSERT INTO user_preferences VALUES('fictional-owner','capability:read','false',0); PRAGMA query_only=ON;").unwrap();
        assert!(matches!(
            registration.prepare_fixed_reader_spec(),
            Err(GmailReaderSpecError::ReadUnavailable)
        ));
    }
}
