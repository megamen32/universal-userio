//! Fixed default ConnectorSecrets source. Actual same-open protection,
//! retained owner/provider/account/ref relation, no raw config getter or
//! provider call. Explicit dormant feature only. Unproved override paths,
//! crypto accounts, DNS/split-host routing and child/sink binding refuse.
use super::{
    ConfiguredMatrixPollSource, MatrixPollRow, MatrixPollSourceError, RetainedMatrixPollSlot,
};
#[path = "../../userio-native-server/src/protected_descriptor_primitives.rs"]
mod protected_descriptor_primitives;
use protected_descriptor_primitives::{effective_owner, open_path_at, Identity};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::{
    ffi::{CStr, CString, OsString},
    fs::{self, File, Metadata},
    io::Read,
    os::{
        fd::{AsRawFd, FromRawFd},
        unix::fs::MetadataExt,
    },
    path::PathBuf,
};
use userio_provider_http::matrix_gap::{ExistingMatrixReadConfig, ExistingMatrixSyncScope};

const ROOT: &str = "/var/lib/universal-userio/connected-secrets";
const PARTS: [&CStr; 4] = [c"var", c"lib", c"universal-userio", c"connected-secrets"];
const MAX_BYTES: u64 = 1024 * 1024;
type Error = MatrixPollSourceError;
fn whitespace(c: char) -> bool {
    c.is_whitespace() || ('\u{1c}'..='\u{1f}').contains(&c)
}
fn select_process_source(
    row: &MatrixPollRow,
    mut get: impl FnMut(&str) -> Option<OsString>,
) -> Result<(), Error> {
    if let Some(root) = get("USERIO_CONNECTION_SECRETS_DIR") {
        if root.to_str() != Some(ROOT) {
            return Err(Error::MissingBinding);
        }
    }
    if let Some(raw) = get("USERIO_MATRIX_CRYPTO_ACCOUNTS") {
        let raw = raw.to_str().ok_or(Error::Incompatible)?;
        if raw
            .split(',')
            .map(|s| s.trim_matches(whitespace))
            .any(|s| s == row.account_id)
        {
            // Crypto account has a separate retained producer; plain sync
            // must not downgrade it to unencrypted polling.
            return Err(Error::MissingBinding);
        }
    }
    Ok(())
}
fn validate(meta: &Metadata, index: usize, owner: (u32, u32)) -> Result<(), Error> {
    let (uid, gid) = owner;
    let mode = meta.mode() & 0o7777;
    // Stronger supported deployment subset than legacy path checks.
    // Unknown UID/group patterns are not claimed equivalent.
    let valid = uid != 0
        && match index {
            0..=2 => meta.is_dir() && (meta.uid() == 0 || meta.uid() == uid) && mode & 0o022 == 0,
            3..=4 => meta.is_dir() && meta.uid() == uid && meta.gid() == gid && mode == 0o700,
            5 => {
                meta.is_file()
                    && meta.uid() == uid
                    && meta.gid() == gid
                    && mode == 0o600
                    && meta.nlink() == 1
                    && (1..=MAX_BYTES).contains(&meta.size())
            }
            _ => false,
        };
    if valid {
        Ok(())
    } else {
        Err(Error::MissingBinding)
    }
}
struct ProtectedVault {
    owner: (u32, u32),
    paths: Vec<PathBuf>,
    descriptors: Vec<File>,
    identities: Vec<Identity>,
    leaf: CString,
}
impl ProtectedVault {
    fn select(row: &MatrixPollRow) -> Result<Self, Error> {
        let key = row
            .reference
            .0
            .strip_prefix("connector:")
            .ok_or(Error::Incompatible)?;
        // Reference was strictly parsed by same-store account producer.
        let leaf = CString::new(format!("{key}.json")).map_err(|_| Error::Incompatible)?;
        let owner = effective_owner();
        let mut paths = vec![PathBuf::from("/")];
        let mut descriptors =
            vec![open_path_at(libc::AT_FDCWD, c"/", true).map_err(|_| Error::MissingBinding)?];
        for part in PARTS
            .iter()
            .copied()
            .chain(std::iter::once(leaf.as_c_str()))
        {
            let directory = descriptors.len() < 5;
            let file = open_path_at(descriptors.last().unwrap().as_raw_fd(), part, directory)
                .map_err(|_| Error::MissingBinding)?;
            paths.push(
                paths
                    .last()
                    .unwrap()
                    .join(part.to_str().map_err(|_| Error::Incompatible)?),
            );
            descriptors.push(file);
        }
        let identities = descriptors
            .iter()
            .enumerate()
            .map(|(i, f)| {
                let meta = f.metadata().map_err(|_| Error::MissingBinding)?;
                validate(&meta, i, owner)?;
                Ok(Identity::from(&meta))
            })
            .collect::<Result<Vec<_>, Error>>()?;
        let source = Self {
            owner,
            paths,
            descriptors,
            identities,
            leaf,
        };
        source.recheck()?;
        Ok(source)
    }
    fn recheck(&self) -> Result<(), Error> {
        if effective_owner() != self.owner {
            return Err(Error::Changed);
        }
        for (i, ((path, fd), identity)) in self
            .paths
            .iter()
            .zip(&self.descriptors)
            .zip(&self.identities)
            .enumerate()
        {
            let pm = fs::symlink_metadata(path).map_err(|_| Error::MissingBinding)?;
            let fm = fd.metadata().map_err(|_| Error::MissingBinding)?;
            validate(&pm, i, self.owner)?;
            validate(&fm, i, self.owner)?;
            if Identity::from(&pm) != *identity || Identity::from(&fm) != *identity {
                return Err(Error::Changed);
            }
        }
        Ok(())
    }
    fn check_read_leaf(&self, file: &File) -> Result<(), Error> {
        let fm = file.metadata().map_err(|_| Error::MissingBinding)?;
        validate(&fm, 5, self.owner)?;
        if Identity::from(&fm) != self.identities[5] {
            return Err(Error::Changed);
        }
        self.recheck()
    }
    fn read_record(&self, row: &MatrixPollRow) -> Result<VaultRecord, Error> {
        self.recheck()?;
        let flags =
            libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC | libc::O_NOCTTY;
        // SAFETY: retained exact parent directory, validated NUL-terminated
        // leaf, no creation; fd checked and transferred once.
        let fd =
            unsafe { libc::openat(self.descriptors[4].as_raw_fd(), self.leaf.as_ptr(), flags) };
        if fd < 0 {
            return Err(Error::MissingBinding);
        }
        let mut file = unsafe { File::from_raw_fd(fd) };
        self.check_read_leaf(&file)?;
        let mut bytes = Vec::new();
        (&mut file)
            .take(MAX_BYTES + 1)
            .read_to_end(&mut bytes)
            .map_err(|_| Error::MissingBinding)?;
        self.check_read_leaf(&file)?;
        if bytes.len() as u64 != self.identities[5].size || bytes.len() as u64 > MAX_BYTES {
            return Err(Error::Changed);
        }
        let decoded = decode_record(&bytes, row)?;
        self.check_read_leaf(&file)?;
        Ok(decoded)
    }
}
#[derive(Deserialize)]
struct VaultRecord {
    provider: String,
    user_id: String,
    account_id: String,
    homeserver: String,
    matrix_user_id: String,
    access_token: String,
}
impl VaultRecord {
    fn same(&self, other: &Self) -> bool {
        self.provider == other.provider
            && self.user_id == other.user_id
            && self.account_id == other.account_id
            && self.homeserver == other.homeserver
            && self.matrix_user_id == other.matrix_user_id
            && self.access_token == other.access_token
    }
}
fn canonical_matrix_user(value: &str) -> bool {
    let Some((local, server)) = value.strip_prefix('@').and_then(|v| v.split_once(':')) else {
        return false;
    };
    if !(1..=255).contains(&local.chars().count())
        || local.chars().any(whitespace)
        || server.is_empty()
    {
        return false;
    }
    let (host, port) = server
        .split_once(':')
        .map_or((server, None), |(host, port)| (host, Some(port)));
    !host.is_empty()
        && host
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-'))
        && port.is_none_or(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()))
}
fn canonical_homeserver(value: &str) -> bool {
    let Some(host) = value.strip_prefix("https://") else {
        return false;
    };
    (2..=251).contains(&host.len())
        && host
            .as_bytes()
            .first()
            .is_some_and(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
        && host
            .as_bytes()
            .last()
            .is_some_and(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
        && !host.contains("..")
        && host
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'.' | b'-'))
}
fn decode_record(bytes: &[u8], row: &MatrixPollRow) -> Result<VaultRecord, Error> {
    // Serde rejects duplicate known fields; never output or log errors/data.
    let decoded: VaultRecord = serde_json::from_slice(bytes).map_err(|_| Error::Incompatible)?;
    if decoded.provider != "matrix"
        || decoded.user_id != row.owner
        || decoded.account_id != row.account_id
        || decoded.matrix_user_id != row.own_user
        || !canonical_matrix_user(&decoded.matrix_user_id)
        || !canonical_homeserver(&decoded.homeserver)
        || decoded.access_token.is_empty()
        || decoded.access_token.len() > 4096
        || decoded
            .access_token
            .bytes()
            .any(|b| b.is_ascii_control() || b == b' ')
    {
        return Err(Error::Incompatible);
    }
    let material = format!(
        "{}\0{}\0{}",
        decoded.user_id, decoded.homeserver, decoded.matrix_user_id
    );
    let digest = format!("{:x}", Sha256::digest(material.as_bytes()));
    if decoded.account_id != format!("matrix:{}", &digest[..28]) {
        return Err(Error::Incompatible);
    }
    Ok(decoded)
}

pub(crate) struct PreparedMatrixPollRead<'a, 'owner, 'store> {
    source: &'a ConfiguredMatrixPollSource<'owner, 'store>,
    row: &'a MatrixPollRow,
    selected_check: Box<dyn Fn(Option<&str>) -> Result<(), Error> + 'a>,
    vault: ProtectedVault,
    config: ExistingMatrixReadConfig,
    scope: ExistingMatrixSyncScope,
    own_user: String,
    include_own: bool,
    reconciliation: bool,
    limit: i64,
}
impl<'source, 'owner, 'store, 'p, 'po, 'ps>
    RetainedMatrixPollSlot<'source, 'owner, 'store, 'p, 'po, 'ps>
{
    // Private effect boundary: only the actual selected source row may
    // reach the vault, and a changed slot/current registry drops the
    // result before constructing an actionable read.
    fn with_verified_selected_row<T>(
        &self,
        effect: impl FnOnce(&MatrixPollRow) -> Result<T, Error>,
    ) -> Result<T, Error> {
        self.recheck()?;
        let value = effect(self.row)?;
        self.recheck()?;
        Ok(value)
    }

    /// The actual scheduler-selected slot is the only credential source.
    /// No all-account vault fanout or caller-selected account/ref/token.
    pub(crate) fn prepare_private_selected_matrix_read<'a>(
        &'a self,
    ) -> Result<PreparedMatrixPollRead<'a, 'owner, 'store>, Error> {
        let row = self.row;
        let (vault, decoded) = self.with_verified_selected_row(|row| {
            select_process_source(row, |key| std::env::var_os(key))?;
            let vault = ProtectedVault::select(row)?;
            let decoded = vault.read_record(row)?;
            select_process_source(row, |key| std::env::var_os(key))?;
            vault.recheck()?;
            Ok((vault, decoded))
        })?;
        let prepared = PreparedMatrixPollRead {
            source: self.source,
            row,
            selected_check: Box::new(move |expected| self.recheck_expected_cursor(expected)),
            vault,
            config: ExistingMatrixReadConfig {
                homeserver: decoded.homeserver,
                token: decoded.access_token,
            },
            scope: ExistingMatrixSyncScope {
                room_ids: vec!["*".into()],
                prior_sync: Some(row.cursor.clone().unwrap_or_default()),
            },
            own_user: decoded.matrix_user_id,
            include_own: true,
            reconciliation: row.cursor.is_none(),
            limit: 1000,
        };
        prepared.recheck()?;
        Ok(prepared)
    }
}
impl PreparedMatrixPollRead<'_, '_, '_> {
    pub(crate) fn recheck(&self) -> Result<(), Error> {
        self.recheck_expected_cursor(self.row.cursor.as_deref())
    }
    fn recheck_expected_cursor(&self, expected: Option<&str>) -> Result<(), Error> {
        (self.selected_check)(expected)?;
        select_process_source(self.row, |key| std::env::var_os(key))?;
        let current = self.vault.read_record(self.row)?;
        if current.homeserver != self.config.homeserver
            || current.access_token != self.config.token
            || current.matrix_user_id != self.own_user
        {
            return Err(Error::Changed);
        }
        self.vault.recheck()?;
        (self.selected_check)(expected)?;
        Ok(())
    }
}

use super::super::configured_connected_poll_source::{
    ConnectedSlotRunFailure, ConnectedSlotRunFailureReason as Failure, ConnectedSlotRunReceipt,
    SelectedMatrixSlot,
};
use super::{ReadStore, VerifiedConfiguredOwner};
use crate::configured_owner_principal::configured_inbound_write::InboundWriteError;
use rusqlite::{Connection, TransactionBehavior};

fn source_failure(error: Error) -> Failure {
    match error {
        Error::Changed | Error::ReadUnavailable | Error::OwnerUnavailable => {
            Failure::CustodyChanged
        }
        _ => Failure::SourceUnavailable,
    }
}

/// Actual one selected ordinary Matrix sync/gap/ingress execution. Existing
/// protected vault and pinned endpoint only, same retained writer. No
/// activation here, no caller event/endpoint/token/cursor, no send authority.
pub(crate) fn run_selected_matrix_slot<'a, 'owner, 'store>(
    store: &'store ReadStore,
    owner: &'owner VerifiedConfiguredOwner<'store>,
    slot: SelectedMatrixSlot<'a, 'owner, 'store>,
    writer: &mut Connection,
) -> Result<ConnectedSlotRunReceipt, ConnectedSlotRunFailure> {
    let mut verified = ConnectedSlotRunReceipt::default();
    let source = owner
        .observe_configured_matrix_poll_sources(store)
        .map_err(|e| verified.failure(source_failure(e)))?;
    let selected = source
        .retain_selected_matrix_slot(slot)
        .map_err(|e| verified.failure(source_failure(e)))?;
    let prepared = selected
        .prepare_private_selected_matrix_read()
        .map_err(|e| verified.failure(source_failure(e)))?;
    let endpoint = prepared
        .resolve_private_matrix_endpoint()
        .map_err(|e| verified.failure(source_failure(e)))?;
    let mut binding = endpoint
        .bind_private_pinned_matrix_sync()
        .map_err(|e| verified.failure(source_failure(e)))?;
    let captured = binding.read_current_private_sync().map_err(|e| {
        verified.failure(match e {
            endpoint_binding::PrivateMatrixSyncError::Proof(_) => Failure::CustodyChanged,
            _ => Failure::ObservationFailed,
        })
    })?;
    let map_projection = |error| {
        verified.failure(match error {
            endpoint_binding::PrivateMatrixPollError::Proof(_) => Failure::CustodyChanged,
            _ => Failure::ObservationFailed,
        })
    };
    let page = captured
        .compose_private_poll_page()
        .map_err(map_projection)?;
    let ingress = page.prepare_private_ingress().map_err(map_projection)?;
    if ingress.is_empty_noop() {
        verified.empty_pages += 1;
        return Ok(verified);
    }
    let mut tx = writer
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|_| verified.failure(Failure::CommitOrReadbackFailed))?;
    let staged = match ingress.stage_selected_complete(&mut tx) {
        Ok(staged) => staged,
        Err(error) => {
            tx.rollback()
                .map_err(|_| verified.failure(Failure::CommitOrReadbackFailed))?;
            return Err(verified.failure(match error {
                InboundWriteError::Scope => Failure::CustodyChanged,
                InboundWriteError::Unsupported => Failure::UnsupportedObservation,
                _ => Failure::IngressUnavailable,
            }));
        }
    };
    tx.commit()
        .map_err(|_| verified.failure(Failure::CommitOrReadbackFailed))?;
    let receipt = staged
        .verify_committed(writer)
        .map_err(|_| verified.failure(Failure::CommitOrReadbackFailed))?;
    verified.record_durable(receipt);
    Ok(verified)
}

#[path = "configured_matrix_endpoint_binding.rs"]
mod endpoint_binding;

#[cfg(test)]
#[path = "configured_matrix_vault_source_tests.rs"]
mod tests;
