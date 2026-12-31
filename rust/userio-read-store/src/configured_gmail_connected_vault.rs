//! Actual retained modern Gmail source from the existing fixed protected
//! ConnectorSecrets and explicit legacy OpenSSL CA contract. No production
//! worker or durable ingress/cursor receipt.
use super::super::{
    configured_connected_vault::{Error as CustodyError, ProtectedVault, ROOT},
    configured_explicit_ca_source::{select_openssl_policy, Policy, RetainedCaSource},
};
use super::{GmailConnectedError as Error, GmailRow, RetainedGmailImap};
use crate::{
    gmail_connected_mime::{project_observation, ParsedGmailObservation},
    gmail_imap_wire::{open_selected_gmail_tls, ImapError, SelectedGmailIdentity},
};
use serde::Deserialize;
use subtle::ConstantTimeEq;
impl From<CustodyError> for Error {
    fn from(error: CustodyError) -> Self {
        match error {
            CustodyError::MissingBinding => Self::MissingBinding,
            CustodyError::Incompatible => Self::Incompatible,
            CustodyError::Changed => Self::Changed,
        }
    }
}
#[derive(Deserialize)]
struct VaultRecord {
    provider: String,
    user_id: String,
    account_id: String,
    host: String,
    port: u16,
    username: String,
    password: String,
}
impl VaultRecord {
    fn identity<'a>(&'a self, row: &GmailRow) -> Result<SelectedGmailIdentity<'a>, Error> {
        SelectedGmailIdentity::from_selected_record(
            &row.user_id,
            &row.account_id,
            &self.user_id,
            &self.account_id,
            &row.display_name,
            &self.provider,
            &self.host,
            self.port,
            &self.username,
            &self.password,
        )
        .map_err(|_| Error::Incompatible)
    }
    fn same(&self, other: &Self) -> bool {
        self.provider == other.provider
            && self.user_id == other.user_id
            && self.account_id == other.account_id
            && self.host == other.host
            && self.port == other.port
            && self.username == other.username
            && bool::from(self.password.as_bytes().ct_eq(other.password.as_bytes()))
    }
}
fn decode_record(bytes: &[u8], row: &GmailRow) -> Result<VaultRecord, Error> {
    let record: VaultRecord = serde_json::from_slice(bytes).map_err(|_| Error::Incompatible)?;
    record.identity(row)?;
    Ok(record)
}
fn read_record(vault: &ProtectedVault, row: &GmailRow) -> Result<VaultRecord, Error> {
    vault
        .read_record(|bytes| decode_record(bytes, row).map_err(|_| CustodyError::Incompatible))
        .map_err(Into::into)
}
fn process_vault_root() -> Result<(), Error> {
    if std::env::var_os("USERIO_CONNECTION_SECRETS_DIR").is_some_and(|s| s.to_str() != Some(ROOT)) {
        return Err(Error::MissingBinding);
    }
    Ok(())
}
struct PreparedGmailImap<'p, 'a, 'owner, 'store> {
    source: &'p RetainedGmailImap<'a, 'owner, 'store>,
    vault: ProtectedVault,
    record: VaultRecord,
    policy: Policy,
    ca: RetainedCaSource,
}
struct ObservedSelectedGmail<'s, 'p, 'a, 'owner, 'store> {
    prepared: &'s PreparedGmailImap<'p, 'a, 'owner, 'store>,
    prior_cursor: Option<String>,
    parsed: ParsedGmailObservation,
}
impl<'p, 'a, 'owner, 'store> PreparedGmailImap<'p, 'a, 'owner, 'store> {
    fn prepare(source: &'p RetainedGmailImap<'a, 'owner, 'store>) -> Result<Self, Error> {
        source.recheck()?;
        process_vault_root()?;
        let policy = select_openssl_policy(|k| std::env::var_os(k))?;
        let ca = RetainedCaSource::select(&policy)?;
        let vault = ProtectedVault::select(&source.row.reference)?;
        let record = read_record(&vault, &source.row)?;
        let prepared = Self {
            source,
            vault,
            record,
            policy,
            ca,
        };
        prepared.recheck()?;
        Ok(prepared)
    }
    fn recheck(&self) -> Result<(), Error> {
        self.source.recheck()?;
        process_vault_root()?;
        if select_openssl_policy(|k| std::env::var_os(k))? != self.policy
            || !self
                .record
                .same(&read_record(&self.vault, &self.source.row)?)
        {
            return Err(Error::Changed);
        }
        self.ca.recheck()?;
        self.source.recheck()
    }
    /// Real fixed provider read via the exact selected source. Private and
    /// currently uncalled until an admitted worker and durable ingress CAS
    /// exists. No cursor update, mark-read, dispatch or arbitrary account.
    fn observe<'s>(&'s self) -> Result<ObservedSelectedGmail<'s, 'p, 'a, 'owner, 'store>, Error> {
        self.recheck()?;
        let prior = self.source.read_cursor()?;
        let identity = self.record.identity(&self.source.row)?;
        let ca = self.ca.read_ca()?;
        let mut verify = || self.recheck().map_err(|_| ImapError::Changed);
        let mut session = open_selected_gmail_tls(&identity, &ca, &mut verify)
            .map_err(|_| Error::MissingBinding)?;
        let raw = session
            .observe_checked(prior.as_deref(), &mut verify)
            .map_err(|_| Error::MissingBinding)?;
        session
            .logout_checked(&mut verify)
            .map_err(|_| Error::MissingBinding)?;
        self.recheck()?;
        if self.source.read_cursor()? != prior {
            return Err(Error::Changed);
        }
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_err(|_| Error::Changed)?
            .as_secs_f64();
        let parsed = project_observation(&self.source.row.account_id, raw, now)
            .map_err(|_| Error::Incompatible)?;
        self.recheck()?;
        if self.source.read_cursor()? != prior {
            return Err(Error::Changed);
        }
        Ok(ObservedSelectedGmail {
            prepared: self,
            prior_cursor: prior,
            parsed,
        })
    }
}
#[cfg(test)]
#[path = "configured_gmail_connected_vault_tests.rs"]
mod tests;
