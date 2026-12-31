//! Exact same-store configured Gmail category observation behind the already
//! verified configured owner and lexical selected alias. Alias syntax alone
//! is not account-file custody, a mailbox address, provider access or sink.
use super::{ConfiguredOwnerError, VerifiedConfiguredOwner};
use crate::ReadStore;
use rusqlite::params;
use userio_core::gmail_role_aliases::GmailAlias;

const REGISTERED_GMAIL_QUERY: &str = "
    SELECT user_id,id,provider,can_read,enabled
    FROM main.provider_accounts
    WHERE user_id=?1 COLLATE BINARY AND provider='gmail' COLLATE BINARY
      AND typeof(credential_ref)='text' AND credential_ref=('himalaya:'||?2) COLLATE BINARY
    ORDER BY id COLLATE BINARY LIMIT 2";

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ConfiguredGmailRegistrationError {
    Owner(ConfiguredOwnerError),
    Missing,
    Ambiguous,
    Incompatible,
    StoreUnavailable,
    Changed,
}
pub(crate) struct ConfiguredGmailRegistration<'a, 's> {
    owner: &'a VerifiedConfiguredOwner<'s>,
    store: &'a ReadStore,
    alias: GmailAlias,
    account_id: String,
}

fn observed_account(
    store: &ReadStore,
    owner: &VerifiedConfiguredOwner<'_>,
    alias: &GmailAlias,
) -> Result<String, ConfiguredGmailRegistrationError> {
    use ConfiguredGmailRegistrationError::*;
    let facts = owner.current_identity(store).map_err(Owner)?;
    if !userio_core::gmail_role_aliases::is_literal_named_himalaya_alias(alias.as_str()) {
        return Err(Incompatible);
    }
    let mut statement = store
        .connection
        .prepare(REGISTERED_GMAIL_QUERY)
        .map_err(|_| StoreUnavailable)?;
    let mut rows = statement
        .query(params![facts.user_id(), alias.as_str()])
        .map_err(|_| StoreUnavailable)?;
    let Some(row) = rows.next().map_err(|_| StoreUnavailable)? else {
        return Err(Missing);
    };
    let uid: String = row.get(0).map_err(|_| StoreUnavailable)?;
    let id: String = row.get(1).map_err(|_| StoreUnavailable)?;
    let provider: String = row.get(2).map_err(|_| StoreUnavailable)?;
    let read: i64 = row.get(3).map_err(|_| StoreUnavailable)?;
    let enabled: i64 = row.get(4).map_err(|_| StoreUnavailable)?;
    if rows.next().map_err(|_| StoreUnavailable)?.is_some() {
        return Err(Ambiguous);
    }
    // Legacy ingress maps source labels from accounts list; require one
    // exact current enabled read account rather than guess duplicate labels,
    // a fallback id alias, or an account without actual configured category.
    if uid != facts.user_id() || id.is_empty() || provider != "gmail" || read != 1 || enabled != 1 {
        return Err(Incompatible);
    }
    owner.current_identity(store).map_err(Owner)?;
    Ok(id)
}
impl<'s> VerifiedConfiguredOwner<'s> {
    pub(crate) fn observe_configured_gmail_registration<'a>(
        &'a self,
        store: &'a ReadStore,
        alias: &GmailAlias,
    ) -> Result<ConfiguredGmailRegistration<'a, 's>, ConfiguredGmailRegistrationError> {
        let account_id = observed_account(store, self, alias)?;
        Ok(ConfiguredGmailRegistration {
            owner: self,
            store,
            alias: alias.clone(),
            account_id,
        })
    }
}
impl ConfiguredGmailRegistration<'_, '_> {
    pub(crate) fn recheck_same_registration(&self) -> Result<(), ConfiguredGmailRegistrationError> {
        if observed_account(self.store, self.owner, &self.alias)? != self.account_id {
            return Err(ConfiguredGmailRegistrationError::Changed);
        }
        Ok(())
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::configured_auth_match::configured_service_match;
    use rusqlite::Connection;
    use userio_core::gmail_role_aliases::parse_alias_file;
    #[test]
    fn exact_public_source_category_same_owner_and_ambiguity_refusal() {
        let connection = Connection::open_in_memory().unwrap();
        connection.execute_batch("CREATE TABLE users(id TEXT,username TEXT,role TEXT);CREATE TABLE settings(key TEXT,value TEXT);
            CREATE TABLE provider_accounts(user_id TEXT,id TEXT,provider TEXT,can_read INTEGER,enabled INTEGER,credential_ref TEXT);
            INSERT INTO users VALUES('fictional-owner','fixture-display','owner');
            INSERT INTO settings VALUES('service_owner_user_id','fictional-owner');
            INSERT INTO provider_accounts VALUES('fictional-owner','account','gmail',1,1,'himalaya:fixture'),('other','foreign','gmail',1,1,'himalaya:fixture'),('fictional-owner','fallback','gmail',1,1,'other'),('fictional-owner','reserved','gmail',1,1,'himalaya:default'),('fictional-owner','uppercase','gmail',1,1,'himalaya:Default');
            PRAGMA query_only=ON;").unwrap();
        let store = ReadStore { connection };
        let verified = store
            .observe_configured_owner(
                configured_service_match("Bearer fictional-gmail", "fictional-gmail")
                    .unwrap()
                    .unwrap(),
            )
            .unwrap();
        let aliases = parse_alias_file(b"fixture\nmissing\ndefault\nDefault\n").ok().unwrap();
        let receipt = verified
            .observe_configured_gmail_registration(&store, &aliases.ordered()[0])
            .ok()
            .unwrap();
        assert_eq!(receipt.account_id, "account");
        assert_eq!(receipt.alias.source(), "gmail:fixture");
        assert!(receipt.recheck_same_registration().is_ok());
        assert!(verified
            .observe_configured_gmail_registration(&store, &aliases.ordered()[1])
            .is_err());
        assert!(matches!(
            verified.observe_configured_gmail_registration(&store, &aliases.ordered()[2]),
            Err(ConfiguredGmailRegistrationError::Incompatible)
        ));
        assert!(verified
            .observe_configured_gmail_registration(&store, &aliases.ordered()[3])
            .is_ok());
        store.connection.execute_batch("PRAGMA query_only=OFF; INSERT INTO provider_accounts VALUES('fictional-owner','duplicate','gmail',1,1,'himalaya:fixture'); PRAGMA query_only=ON;").unwrap();
        assert!(matches!(
            receipt.recheck_same_registration(),
            Err(ConfiguredGmailRegistrationError::Ambiguous)
        ));
    }
}

#[cfg(unix)]
#[path = "configured_gmail_reader_spec.rs"]
mod reader_spec;
