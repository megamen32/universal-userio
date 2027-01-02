//! A dormant transition contract, not a WAL effect or recovery method.
//! SQLite OP_JournalMode cannot be enclosed in a caller transaction when
//! changing to/from WAL. It opens a Btree write transaction which modifies
//! the persistent page-1 format bytes and may commit through a rollback
//! journal. Failure or connection close does not prove that the header was
//! restored. No automatic retry, reverse PRAGMA, deletion, or reopen.
use super::super::super::{MountPathIdentity, PrivatePathFacts};
use super::{BusyPolicyError, PendingRollbackPolicy};

// The audited libsqlite3-sys-0.35.0 source, not a claim about the deployed
// system SQLite, which is not bundled by the current read-store manifest.
const EXACT_WAL_COMMAND: &str = "PRAGMA journal_mode=WAL";
const AUDITED_SQLITE_VERSION: u32 = 3_050_002;
const AUDITED_SQLITE_SOURCE_ID: &str =
    "2025-06-28 14:00:48 2af157d77fb1304a74176eaee7fbc7c7e932d946bf25325e9c26c91db19e3079";
const INITIAL_WAL_INDEX_PAGE: u64 = 32_768;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(in super::super::super) enum WalTransitionBlocker {
    MissingIndependentActivation,
    MissingExclusiveDeployment,
    MissingExactRuntimeBuild,
    MissingBackupRecovery,
    MissingSidecarCustody,
}

/// Expected delta from the audited SQLite sqlite3BtreeSetVersion and
/// pager_write_changecounter for this narrowly retained DELETE connection.
/// Any other change remains unsupported. This alone proves no disk state.
struct ExpectedWalHeader([u8; 100]);
impl ExpectedWalHeader {
    fn from_rollback(before: &[u8; 100]) -> Self {
        let mut after = *before;
        after[18..20].copy_from_slice(&[2, 2]);
        let counter = u32::from_be_bytes(before[24..28].try_into().expect("fixed counter range"))
            .wrapping_add(1)
            .to_be_bytes();
        after[24..28].copy_from_slice(&counter);
        after[92..96].copy_from_slice(&counter);
        after[96..100].copy_from_slice(&AUDITED_SQLITE_VERSION.to_be_bytes());
        Self(after)
    }
}

/// A retained, real same-connection busy/owner/path recheck precedes the
/// plan. No command accessor, connection getter, permission or execution.
/// Even a completely expected projected state below remains unverified.
pub(in super::super::super) struct PendingWalTransition<'a> {
    busy: &'a PendingRollbackPolicy,
    expected: ExpectedWalHeader,
}

impl PendingRollbackPolicy {
    pub(in super::super::super) fn prepare_wal_transition(
        &self,
    ) -> Result<PendingWalTransition<'_>, BusyPolicyError> {
        self.recheck()?;
        Ok(PendingWalTransition {
            busy: self,
            expected: ExpectedWalHeader::from_rollback(&self.header),
        })
    }
}

// These are projections only. The existing preflight deliberately refuses
// sidecars. A separately reviewed post-transition producer would need to
// derive these from the same path/connection and independently prove that
// SQLite created each one. No metadata-supplied authority is accepted.
struct ProjectedSidecar<'a> {
    metadata: &'a MountPathIdentity,
    links: u32,
    size: u64,
    matching_own_descriptors: usize,
}
struct ProjectedTransitionState<'a> {
    main: &'a PrivatePathFacts,
    header: &'a [u8; 100],
    journal_present: bool,
    wal: Option<ProjectedSidecar<'a>>,
    shm: Option<ProjectedSidecar<'a>>,
    reported_mode: Option<&'a str>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum ProjectedWalOutcome {
    ProjectedRollbackShapeUnverified,
    ProjectedWalShapeUnverified,
    IndeterminateNeverRetry,
}

fn acceptable_sidecar(sidecar: &ProjectedSidecar<'_>, main: &MountPathIdentity, size: u64) -> bool {
    let candidate = &sidecar.metadata;
    let path = &candidate.path;
    candidate.mount_id == main.mount_id
        && candidate.filesystem == main.filesystem
        && path.device == main.path.device
        && path.inode != main.path.inode
        && path.uid == main.path.uid
        && path.gid == main.path.gid
        && path.mode == (libc::S_IFREG as u32 | 0o600)
        && sidecar.links == 1
        && sidecar.size == size
        && sidecar.matching_own_descriptors == 1
}

fn expected_sidecars(state: &ProjectedTransitionState<'_>, main: &MountPathIdentity) -> bool {
    if state.journal_present {
        return false;
    }
    match (&state.wal, &state.shm) {
        (None, None) => true, // immediate mode change before first WAL access
        (Some(wal), Some(shm)) => {
            // No WAL frames are permitted by this narrow source-only stage.
            // Even these exact metadata shapes cannot prove SQLite ownership.
            acceptable_sidecar(wal, main, 0)
                && acceptable_sidecar(shm, main, INITIAL_WAL_INDEX_PAGE)
                && wal.metadata.path.inode != shm.metadata.path.inode
        }
        _ => false,
    }
}

fn classify_shape(
    before_header: &[u8; 100],
    expected: &ExpectedWalHeader,
    before: &PrivatePathFacts,
    state: &ProjectedTransitionState<'_>,
) -> ProjectedWalOutcome {
    use ProjectedWalOutcome::*;
    if state.main != before || state.journal_present {
        return IndeterminateNeverRetry;
    }
    if state.header == before_header && state.wal.is_none() && state.shm.is_none() {
        // Even a matching rollback shape is not proof that no transient
        // changes happened or that an attempted transition can be retried.
        return ProjectedRollbackShapeUnverified;
    }
    let Some(main) = before.chain.last() else {
        return IndeterminateNeverRetry;
    };
    if state.header == &expected.0
        && state.reported_mode == Some("wal")
        && expected_sidecars(state, main)
    {
        return ProjectedWalShapeUnverified;
    }
    IndeterminateNeverRetry
}

impl PendingWalTransition<'_> {
    pub(in super::super::super) fn blocked(&self) -> [WalTransitionBlocker; 5] {
        [
            WalTransitionBlocker::MissingIndependentActivation,
            WalTransitionBlocker::MissingExclusiveDeployment,
            WalTransitionBlocker::MissingExactRuntimeBuild,
            WalTransitionBlocker::MissingBackupRecovery,
            WalTransitionBlocker::MissingSidecarCustody,
        ]
    }
    fn classify_projected(&self, state: &ProjectedTransitionState<'_>) -> ProjectedWalOutcome {
        classify_shape(
            &self.busy.header,
            &self.expected,
            &self.busy.scope.facts,
            state,
        )
    }
}

#[path = "private_path_writer_wal_runtime.rs"]
#[allow(dead_code)]
mod runtime_identity;
#[cfg(feature = "audited-writer-sqlite")]
pub(crate) use runtime_identity::audited_writer_sqlite_compiled_check;

#[cfg(test)]
#[path = "private_path_writer_wal_transition_tests.rs"]
mod tests;

#[cfg(feature = "audited-writer-sqlite")]
pub(crate) use runtime_identity::rehearse_restored_writer_stage;

#[cfg(all(feature = "audited-writer-sqlite", feature = "raw-http-transport"))]
pub(crate) use runtime_identity::{activate_restored_writer_stage, ActivatedPrimaryStage};
