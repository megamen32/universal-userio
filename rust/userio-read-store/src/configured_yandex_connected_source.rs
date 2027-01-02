//! Actual selected local Yandex Xiva read source. The existing remote
//! Telemost Python SSH route is not silently replaced by local I/O.
//! Retained owner/slot/vault/CA and selected catalog text writer.
//! Historical backfill and global poll completion remain separately unbound.
#[path = "configured_yandex_catalog.rs"]
mod catalog;
use super::{
    configured_connected_poll_source::SelectedYandexSlot,
    configured_connected_vault::{Error as CustodyError, ProtectedVault, ROOT},
    configured_explicit_ca_source::{select_openssl_policy, Policy, RetainedCaSource},
    VerifiedConfiguredOwner,
};
use crate::{gmail_tls_context::selected_tls_config, ReadStore};
pub(crate) use catalog::run_selected_yandex_catalog;
use ring::rand::{SecureRandom, SystemRandom};
use rusqlite::params;
use serde::{
    de::{MapAccess, Visitor},
    Deserialize, Deserializer,
};
use serde_json::Value;
use std::ffi::OsString;
use subtle::ConstantTimeEq;
use userio_yandex_adapter::{open_selected_history, validate_cookie_header, ReadError};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum YandexConnectedError {
    Scope,
    Changed,
    SourceUnavailable,
    ObservationFailed,
}
type Error = YandexConnectedError;
#[derive(Eq, PartialEq)]
struct AccountRow {
    user: String,
    account: String,
    credential: String,
}
fn canonical_uid(value: &str) -> bool {
    value
        .parse::<u64>()
        .is_ok_and(|v| v > 0 && v.to_string() == value)
}
fn selected_row(
    store: &ReadStore,
    owner: &VerifiedConfiguredOwner<'_>,
    slot: &SelectedYandexSlot<'_, '_, '_>,
) -> Result<AccountRow, Error> {
    slot.recheck_scope(store, owner)
        .map_err(|_| Error::Changed)?;
    let own = owner.current_identity(store).map_err(|_| Error::Changed)?;
    let account = slot.account_id();
    if !account.strip_prefix("yandex:").is_some_and(canonical_uid) {
        return Err(Error::Scope);
    }
    let mut statement=store.connection.prepare("SELECT user_id,id,provider,credential_ref,enabled,can_read FROM main.provider_accounts WHERE user_id=?1 COLLATE BINARY AND id=?2 COLLATE BINARY LIMIT 2").map_err(|_|Error::SourceUnavailable)?;
    let mut rows = statement
        .query(params![own.user_id(), account])
        .map_err(|_| Error::SourceUnavailable)?;
    let row = rows
        .next()
        .map_err(|_| Error::SourceUnavailable)?
        .ok_or(Error::Scope)?;
    let actual: (String, String, String, String, i64, i64) = (
        row.get(0).map_err(|_| Error::Scope)?,
        row.get(1).map_err(|_| Error::Scope)?,
        row.get(2).map_err(|_| Error::Scope)?,
        row.get(3).map_err(|_| Error::Scope)?,
        row.get(4).map_err(|_| Error::Scope)?,
        row.get(5).map_err(|_| Error::Scope)?,
    );
    let (user, id, provider, credential, enabled, read) = actual;
    if rows.next().map_err(|_| Error::SourceUnavailable)?.is_some()
        || user != own.user_id()
        || id != account
        || provider != "yandex"
        || enabled != 1
        || read != 1
        || !credential.strip_prefix("connector:").is_some_and(|v| {
            (24..=64).contains(&v.len())
                && v.bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
        })
    {
        return Err(Error::Scope);
    }
    Ok(AccountRow {
        user,
        account: id,
        credential,
    })
}

/// Preserve the actual JSON cookie dictionary order for the legacy Cookie
/// header. Reject repeated names rather than ambiguous merging.
fn ordered_cookie_map<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Vec<(String, String)>, D::Error> {
    struct Ordered;
    impl<'de> Visitor<'de> for Ordered {
        type Value = Vec<(String, String)>;
        fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            formatter.write_str("unique cookie dictionary")
        }
        fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
            let mut names = std::collections::BTreeSet::new();
            let mut result = Vec::new();
            while let Some((name, value)) = map.next_entry::<String, String>()? {
                if !names.insert(name.clone()) {
                    return Err(serde::de::Error::custom("duplicate cookie name"));
                }
                result.push((name, value));
            }
            Ok(result)
        }
    }
    deserializer.deserialize_map(Ordered)
}
#[derive(Deserialize)]
#[serde(untagged)]
enum Uid {
    Text(String),
    Number(u64),
}
impl Uid {
    fn canonical(self) -> String {
        match self {
            Self::Text(v) => v,
            Self::Number(v) => v.to_string(),
        }
    }
}
#[derive(Deserialize)]
struct DecodedRecord {
    provider: String,
    user_id: String,
    account_id: String,
    uid: Uid,
    guid: String,
    #[serde(deserialize_with = "ordered_cookie_map")]
    cookies: Vec<(String, String)>,
}
struct VaultRecord {
    uid: String,
    guid: String,
    cookie: String,
}
impl VaultRecord {
    fn same(&self, other: &Self) -> bool {
        self.uid == other.uid
            && self.guid == other.guid
            && bool::from(self.cookie.as_bytes().ct_eq(other.cookie.as_bytes()))
    }
}
fn decode_record(bytes: &[u8], row: &AccountRow) -> Result<VaultRecord, Error> {
    let value: DecodedRecord = serde_json::from_slice(bytes).map_err(|_| Error::Scope)?;
    let uid = value.uid.canonical();
    if value.provider != "yandex"
        || value.user_id != row.user
        || value.account_id != row.account
        || !canonical_uid(&uid)
        || row.account.strip_prefix("yandex:") != Some(uid.as_str())
        || value.guid.is_empty()
        || value.guid.len() > 200
        || !value.guid.is_ascii()
        || value
            .guid
            .chars()
            .any(|c| c.is_control() || c.is_whitespace())
    {
        return Err(Error::Scope);
    }
    if value
        .cookies
        .iter()
        .any(|(name, val)| name.contains([';', '=']) || val.contains(';'))
    {
        return Err(Error::Scope);
    }
    let cookie = value
        .cookies
        .iter()
        .map(|(name, value)| format!("{name}={value}"))
        .collect::<Vec<_>>()
        .join("; ");
    if !validate_cookie_header(&cookie) {
        return Err(Error::Scope);
    }
    Ok(VaultRecord {
        uid,
        guid: value.guid,
        cookie,
    })
}
fn process_route(mut get: impl FnMut(&str) -> Option<OsString>) -> Result<Policy, Error> {
    // Legacy _read_command selects local iff USERIO_TELEMOST_LOCAL == "1".
    // Remote SSH sidecar routes need separate actual remote custody.
    if get("USERIO_TELEMOST_LOCAL").as_deref() != Some(std::ffi::OsStr::new("1"))
        || get("USERIO_CONNECTION_SECRETS_DIR").is_some_and(|v| v.to_str() != Some(ROOT))
    {
        return Err(Error::SourceUnavailable);
    }
    select_openssl_policy(get).map_err(|_| Error::SourceUnavailable)
}
fn read_record(vault: &ProtectedVault, row: &AccountRow) -> Result<VaultRecord, Error> {
    vault
        .read_record(|raw| decode_record(raw, row).map_err(|_| CustodyError::Incompatible))
        .map_err(|e| match e {
            CustodyError::Changed => Error::Changed,
            _ => Error::SourceUnavailable,
        })
}
fn fresh_id() -> Result<String, Error> {
    let mut value = [0u8; 16];
    SystemRandom::new()
        .fill(&mut value)
        .map_err(|_| Error::SourceUnavailable)?;
    value[6] = (value[6] & 0x0f) | 0x40;
    value[8] = (value[8] & 0x3f) | 0x80;
    Ok(value
        .iter()
        .map(|v| format!("{v:02x}"))
        .collect::<Vec<_>>()
        .concat())
}
pub(crate) struct RetainedYandex<'a, 'owner, 'store> {
    store: &'store ReadStore,
    owner: &'owner VerifiedConfiguredOwner<'store>,
    slot: SelectedYandexSlot<'a, 'owner, 'store>,
    row: AccountRow,
    vault: ProtectedVault,
    record: VaultRecord,
    policy: Policy,
    ca: RetainedCaSource,
}
/// Sealed provider observation. Only a later exact selected writer may
/// consume this through the same retained source; no cursor receipt.
pub(crate) struct ObservedYandexCatalog<'s, 'a, 'owner, 'store> {
    source: &'s RetainedYandex<'a, 'owner, 'store>,
    value: Value,
    prior_sync_ready: Option<String>,
}
impl<'a, 'owner, 'store> RetainedYandex<'a, 'owner, 'store> {
    pub(crate) fn prepare(
        store: &'store ReadStore,
        owner: &'owner VerifiedConfiguredOwner<'store>,
        slot: SelectedYandexSlot<'a, 'owner, 'store>,
    ) -> Result<Self, Error> {
        let policy = process_route(|k| std::env::var_os(k))?;
        let row = selected_row(store, owner, &slot)?;
        let vault =
            ProtectedVault::select(&row.credential).map_err(|_| Error::SourceUnavailable)?;
        let record = read_record(&vault, &row)?;
        let ca = RetainedCaSource::select(&policy).map_err(|_| Error::SourceUnavailable)?;
        let source = Self {
            store,
            owner,
            slot,
            row,
            vault,
            record,
            policy,
            ca,
        };
        source.recheck()?;
        Ok(source)
    }
    fn recheck(&self) -> Result<(), Error> {
        if process_route(|k| std::env::var_os(k))? != self.policy
            || selected_row(self.store, self.owner, &self.slot)? != self.row
            || !self.record.same(&read_record(&self.vault, &self.row)?)
        {
            return Err(Error::Changed);
        }
        self.ca.recheck().map_err(|_| Error::Changed)?;
        self.slot
            .recheck_scope(self.store, self.owner)
            .map_err(|_| Error::Changed)
    }
    /// Existing default poll reads the account catalog with limit=20,
    /// no peer or cursor provided. Later per-peer backfill must be bound
    /// to the exact sealed catalog and durable preference, not arbitrary.
    pub(crate) fn observe_catalog(
        &self,
    ) -> Result<ObservedYandexCatalog<'_, 'a, 'owner, 'store>, Error> {
        self.recheck()?;
        let prior_sync_ready = catalog::sync_ready(&self.store.connection, &self.row)?;
        let ca = self.ca.read_ca().map_err(|_| Error::Changed)?;
        let tls = selected_tls_config(&ca).map_err(|_| Error::SourceUnavailable)?;
        let session = fresh_id()?;
        let who = fresh_id()?;
        let history = fresh_id()?;
        let mut verify = || {
            self.recheck().map_err(|_| ReadError::Changed)?;
            if catalog::sync_ready(&self.store.connection, &self.row)
                .map_err(|_| ReadError::Changed)?
                != prior_sync_ready
            {
                return Err(ReadError::Changed);
            }
            Ok(())
        };
        let value = open_selected_history(
            tls,
            &self.record.uid,
            &self.record.guid,
            &self.record.cookie,
            &session,
            [&who, &history],
            "",
            0,
            20,
            &mut verify,
        )
        .map_err(|e| match e {
            ReadError::Changed => Error::Changed,
            ReadError::Scope | ReadError::Authentication => Error::Scope,
            _ => Error::ObservationFailed,
        })?;
        verify().map_err(|_| Error::Changed)?;
        Ok(ObservedYandexCatalog {
            source: self,
            value,
            prior_sync_ready,
        })
    }
}
impl ObservedYandexCatalog<'_, '_, '_, '_> {
    pub(crate) fn current_chat_count(&self) -> Result<usize, Error> {
        self.source.recheck()?;
        self.value
            .get("chats")
            .and_then(Value::as_array)
            .map(Vec::len)
            .ok_or(Error::ObservationFailed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_synthetic_registered_owner_cookie_and_local_tls_policy() {
        let row = AccountRow {
            user: "fixture-owner".into(),
            account: "yandex:123".into(),
            credential: format!("connector:{}", "a".repeat(48)),
        };
        let raw=br#"{"provider":"yandex","user_id":"fixture-owner","account_id":"yandex:123","uid":123,"guid":"fixture-guid","cookies":{"b":"second","a":"first"}}"#;
        let record = decode_record(raw, &row).unwrap();
        assert_eq!(record.uid, "123");
        assert_eq!(record.cookie, "b=second; a=first");
        assert!(!record.same(&decode_record(br#"{"provider":"yandex","user_id":"fixture-owner","account_id":"yandex:123","uid":"123","guid":"fixture-guid","cookies":{"b":"changed","a":"first"}}"#,&row).unwrap()));
        assert!(decode_record(br#"{"provider":"yandex","user_id":"foreign","account_id":"yandex:123","uid":"123","guid":"fixture-guid","cookies":{"a":"first"}}"#,&row).is_err());
        assert!(decode_record(br#"{"provider":"yandex","user_id":"fixture-owner","account_id":"yandex:123","uid":"124","guid":"fixture-guid","cookies":{"a":"first"}}"#,&row).is_err());
        assert!(decode_record(br#"{"provider":"yandex","user_id":"fixture-owner","account_id":"yandex:123","uid":"123","guid":"fixture-guid","cookies":{"a":"first","a":"second"}}"#,&row).is_err());
        assert!(process_route(|k| match k {
            "USERIO_TELEMOST_LOCAL" => Some("1".into()),
            "SSL_CERT_FILE" => Some("/etc/ssl/fixture.pem".into()),
            "SSL_CERT_DIR" => Some("/etc/ssl/fixture-empty".into()),
            _ => None,
        })
        .is_ok());
        assert!(process_route(|k| match k {
            "USERIO_TELEMOST_SSH_HOST" => Some("192.168.2.5".into()),
            _ => None,
        })
        .is_err());
        assert!(process_route(|k| (k == "USERIO_TELEMOST_LOCAL").then(|| "1".into())).is_err());
        assert!(selected_tls_config(include_bytes!(
            "../../userio-provider-http/tests/fixtures/semantic_fictional_ca.pem"
        ))
        .is_ok());
        assert!(selected_tls_config(b"fictional malformed CA").is_err());
    }
}
