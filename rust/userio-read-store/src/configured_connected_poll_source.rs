//! Owner-local subset of the existing legacy UserAccountPoller ordered account
//! snapshot. The credential category is a fixed SQL predicate only; no
//! credential value, cross-owner row, account grant or worker is returned.
//! This is not a claim that the global multi-owner poll runtime is bound.
use super::{ConfiguredOwnerError, VerifiedConfiguredOwner};
use crate::ReadStore;
use rusqlite::params;
use std::{collections::BTreeSet, time::Duration};

#[path = "../../userio-core/src/connected_poll_schedule.rs"]
mod schedule;
use schedule::ConnectedPollBatch;
pub(crate) use schedule::ConnectedPollCursor;

/// Counts only from actual verified committed selected pages. No transport
/// acknowledgement, credential, cursor content or cross-owner identity.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) struct ConnectedSlotRunReceipt {
    pub(crate) durable_pages: usize,
    pub(crate) inserted: usize,
    pub(crate) existing: usize,
    pub(crate) metadata_changed: usize,
    pub(crate) cursor_changes: usize,
    pub(crate) empty_pages: usize,
}
impl ConnectedSlotRunReceipt {
    pub(in crate::configured_owner_principal) fn record_durable(
        &mut self,
        receipt: super::configured_inbound_write::page::DurableTextPageReceipt,
    ) {
        let (inserted, existing, metadata_changed) = receipt.counts();
        self.durable_pages += 1;
        self.inserted += inserted;
        self.existing += existing;
        self.metadata_changed += metadata_changed;
        self.cursor_changes += usize::from(receipt.cursor_readback().2);
    }
    pub(in crate::configured_owner_principal) fn failure(
        self,
        reason: ConnectedSlotRunFailureReason,
    ) -> ConnectedSlotRunFailure {
        ConnectedSlotRunFailure {
            verified: self,
            reason,
        }
    }
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ConnectedSlotRunFailureReason {
    SourceUnavailable,
    ObservationFailed,
    UnsupportedObservation,
    IngressUnavailable,
    CustodyChanged,
    CommitOrReadbackFailed,
}
impl ConnectedSlotRunFailureReason {
    /// Stop the stage worker; do not retry an uncertain effect or continue
    /// with another slot after a custody or commit/readback failure.
    pub(crate) fn fatal(self) -> bool {
        matches!(self, Self::CustodyChanged | Self::CommitOrReadbackFailed)
    }
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct ConnectedSlotRunFailure {
    pub(crate) verified: ConnectedSlotRunReceipt,
    pub(crate) reason: ConnectedSlotRunFailureReason,
}

const CONNECTED_POLL_QUERY: &str = "
    SELECT user_id,id,provider,can_read,enabled
    FROM main.provider_accounts
    WHERE user_id=?1 COLLATE BINARY AND enabled=1
      AND provider IN ('matrix','email','vk','max','yandex','dion')
      AND credential_ref LIKE 'connector:%'
    ORDER BY user_id,id LIMIT 10001";

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ConnectedOwnerPollError {
    Owner(ConfiguredOwnerError),
    ReadUnavailable,
    StoreUnavailable,
    Incompatible,
    Changed,
    SlotUnavailable,
    ScopeMismatch,
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum ProviderCategory {
    Matrix,
    Email,
    Vk,
    Max,
    Yandex,
    Dion,
}
impl ProviderCategory {
    fn parse(value: &str) -> Option<Self> {
        Some(match value {
            "matrix" => Self::Matrix,
            "email" => Self::Email,
            "vk" => Self::Vk,
            "max" => Self::Max,
            "yandex" => Self::Yandex,
            "dion" => Self::Dion,
            _ => return None,
        })
    }
}
#[derive(Eq, PartialEq)]
struct ConnectedPollRow {
    account_id: String,
    category: ProviderCategory,
    can_read: bool,
}

fn observe_rows(
    store: &ReadStore,
    owner: &VerifiedConfiguredOwner<'_>,
) -> Result<Vec<ConnectedPollRow>, ConnectedOwnerPollError> {
    use ConnectedOwnerPollError::*;
    let identity = owner.current_identity(store).map_err(Owner)?;
    let capabilities = store
        .observe_configured_capabilities(owner)
        .map_err(|_| ReadUnavailable)?;
    if !capabilities
        .current_values()
        .map_err(|_| ReadUnavailable)?
        .read()
    {
        return Err(ReadUnavailable);
    }
    let mut statement = store
        .connection
        .prepare(CONNECTED_POLL_QUERY)
        .map_err(|_| StoreUnavailable)?;
    let mut rows = statement
        .query(params![identity.user_id()])
        .map_err(|_| StoreUnavailable)?;
    let mut result = Vec::new();
    let mut seen = BTreeSet::new();
    while let Some(row) = rows.next().map_err(|_| StoreUnavailable)? {
        let uid: String = row.get(0).map_err(|_| Incompatible)?;
        let account_id: String = row.get(1).map_err(|_| Incompatible)?;
        let provider: String = row.get(2).map_err(|_| Incompatible)?;
        let read: i64 = row.get(3).map_err(|_| Incompatible)?;
        let enabled: i64 = row.get(4).map_err(|_| Incompatible)?;
        let category = ProviderCategory::parse(&provider).ok_or(Incompatible)?;
        if result.len() >= 10_000
            || uid != identity.user_id()
            || account_id.is_empty()
            || account_id.chars().any(char::is_control)
            || enabled != 1
            || !matches!(read, 0 | 1)
            || !seen.insert(account_id.clone())
        {
            return Err(Incompatible);
        }
        // A global worker receipt is bound to one exact persisted slot.
        // The ordinary configured HTTP observer still sees its full owner-local snapshot.
        if owner.selected_poll_account().is_some_and(|(selected, category)| selected != account_id || category != provider) {
            continue;
        }
        // Keep read-disabled and unsupported roles in their actual legacy
        // position; another category must not consume their scheduling slot.
        result.push(ConnectedPollRow {
            account_id,
            category,
            can_read: read == 1,
        });
    }
    drop(rows);
    drop(statement);
    owner.current_identity(store).map_err(Owner)?;
    if !capabilities
        .current_values()
        .map_err(|_| ReadUnavailable)?
        .read()
    {
        return Err(ReadUnavailable);
    }
    Ok(result)
}

pub(crate) struct ConfiguredConnectedPollSource<'owner, 'store> {
    store: &'store ReadStore,
    owner: &'owner VerifiedConfiguredOwner<'store>,
    rows: Vec<ConnectedPollRow>,
}
impl<'store> VerifiedConfiguredOwner<'store> {
    pub(crate) fn observe_configured_connected_poll_source<'owner>(
        &'owner self,
        store: &'store ReadStore,
    ) -> Result<ConfiguredConnectedPollSource<'owner, 'store>, ConnectedOwnerPollError> {
        let rows = observe_rows(store, self)?;
        Ok(ConfiguredConnectedPollSource {
            store,
            owner: self,
            rows,
        })
    }
}
impl<'owner, 'store> ConfiguredConnectedPollSource<'owner, 'store> {
    pub(crate) fn recheck(&self) -> Result<(), ConnectedOwnerPollError> {
        if observe_rows(self.store, self.owner)? != self.rows {
            return Err(ConnectedOwnerPollError::Changed);
        }
        Ok(())
    }
    pub(crate) fn next_batch<'a>(
        &'a self,
        cursor: &mut ConnectedPollCursor,
    ) -> Result<SelectedConnectedPollBatch<'a, 'owner, 'store>, ConnectedOwnerPollError> {
        self.recheck()?;
        Ok(SelectedConnectedPollBatch {
            source: self,
            batch: cursor.next(&self.rows),
        })
    }
}

pub(crate) struct SelectedConnectedPollBatch<'a, 'owner, 'store> {
    source: &'a ConfiguredConnectedPollSource<'owner, 'store>,
    batch: ConnectedPollBatch<'a, ConnectedPollRow>,
}
impl<'a, 'owner, 'store> SelectedConnectedPollBatch<'a, 'owner, 'store> {
    pub(crate) fn selected_count(&self) -> usize {
        self.batch.selected.len()
    }
    pub(crate) fn max_concurrent(&self) -> usize {
        self.batch.max_concurrent
    }
    pub(crate) fn wait_after_iteration(&self) -> Duration {
        self.batch.wait_after_iteration
    }
    /// Only a selected Matrix read slot may be compared with the existing
    /// Matrix poll source; no other category is silently changed to Matrix,
    /// Gmail or SMS. None means unavailable role here, not permission.
    pub(crate) fn matrix_slot(
        &self,
        index: usize,
    ) -> Result<Option<SelectedMatrixSlot<'a, 'owner, 'store>>, ConnectedOwnerPollError> {
        self.source.recheck()?;
        let row = self
            .batch
            .selected
            .get(index)
            .copied()
            .ok_or(ConnectedOwnerPollError::SlotUnavailable)?;
        Ok(
            (row.category == ProviderCategory::Matrix && row.can_read).then_some(
                SelectedMatrixSlot {
                    source: self.source,
                    row,
                },
            ),
        )
    }
    pub(crate) fn max_slot(
        &self,
        index: usize,
    ) -> Result<Option<SelectedMaxSlot<'a, 'owner, 'store>>, ConnectedOwnerPollError> {
        self.source.recheck()?;
        let row = self
            .batch
            .selected
            .get(index)
            .copied()
            .ok_or(ConnectedOwnerPollError::SlotUnavailable)?;
        Ok(
            (row.category == ProviderCategory::Max && row.can_read).then_some(SelectedMaxSlot {
                source: self.source,
                row,
            }),
        )
    }
    pub(crate) fn vk_slot(&self,index:usize)->Result<Option<SelectedVkSlot<'a,'owner,'store>>,ConnectedOwnerPollError>{
        self.source.recheck()?;
        let row=self.batch.selected.get(index).copied().ok_or(ConnectedOwnerPollError::SlotUnavailable)?;
        Ok((row.category==ProviderCategory::Vk && row.can_read).then_some(SelectedVkSlot{source:self.source,row}))
    }
    pub(crate) fn yandex_slot(&self,index:usize)->Result<Option<SelectedYandexSlot<'a,'owner,'store>>,ConnectedOwnerPollError>{
        self.source.recheck()?;
        let row=self.batch.selected.get(index).copied().ok_or(ConnectedOwnerPollError::SlotUnavailable)?;
        Ok((row.category==ProviderCategory::Yandex && row.can_read).then_some(SelectedYandexSlot{source:self.source,row}))
    }
    pub(crate) fn email_slot(
        &self,
        index: usize,
    ) -> Result<Option<SelectedEmailSlot<'a, 'owner, 'store>>, ConnectedOwnerPollError> {
        self.source.recheck()?;
        let row = self
            .batch
            .selected
            .get(index)
            .copied()
            .ok_or(ConnectedOwnerPollError::SlotUnavailable)?;
        Ok(
            (row.category == ProviderCategory::Email && row.can_read).then_some(
                SelectedEmailSlot {
                    source: self.source,
                    row,
                },
            ),
        )
    }
}

/// Exact selected row and its retained current owner snapshot. The Matrix
/// source may compare its own row, never receive an arbitrary account ID.
pub(crate) struct SelectedMatrixSlot<'a, 'owner, 'store> {
    source: &'a ConfiguredConnectedPollSource<'owner, 'store>,
    row: &'a ConnectedPollRow,
}
impl SelectedMatrixSlot<'_, '_, '_> {
    pub(super) fn recheck_scope(
        &self,
        store: &ReadStore,
        owner: &VerifiedConfiguredOwner<'_>,
    ) -> Result<(), ConnectedOwnerPollError> {
        if !std::ptr::eq(self.source.store, store) || !std::ptr::eq(self.source.owner, owner) {
            return Err(ConnectedOwnerPollError::ScopeMismatch);
        }
        self.source.recheck()
    }
    pub(super) fn matches_account(&self, account_id: &str) -> bool {
        self.row.account_id == account_id
    }
    pub(super) fn account_id(&self) -> &str { &self.row.account_id }

}

/// The same retained MAX slot, not an arbitrary account ID or grant.
pub(crate) struct SelectedMaxSlot<'a, 'owner, 'store> {
    source: &'a ConfiguredConnectedPollSource<'owner, 'store>,
    row: &'a ConnectedPollRow,
}
impl SelectedMaxSlot<'_, '_, '_> {
    pub(super) fn recheck_scope(
        &self,
        store: &ReadStore,
        owner: &VerifiedConfiguredOwner<'_>,
    ) -> Result<(), ConnectedOwnerPollError> {
        if !std::ptr::eq(self.source.store, store) || !std::ptr::eq(self.source.owner, owner) {
            return Err(ConnectedOwnerPollError::ScopeMismatch);
        }
        self.source.recheck()
    }
    pub(super) fn account_id(&self) -> &str {
        &self.row.account_id
    }
}

/// Exact retained VK account slot; the provider source must check the
/// actual same-store account and protected personal credential.
pub(crate) struct SelectedVkSlot<'a,'owner,'store>{
    source:&'a ConfiguredConnectedPollSource<'owner,'store>,
    row:&'a ConnectedPollRow,
}
impl SelectedVkSlot<'_,'_,'_>{
    pub(super) fn recheck_scope(&self,store:&ReadStore,owner:&VerifiedConfiguredOwner<'_>)->Result<(),ConnectedOwnerPollError>{
        if !std::ptr::eq(self.source.store,store)||!std::ptr::eq(self.source.owner,owner){return Err(ConnectedOwnerPollError::ScopeMismatch);}
        self.source.recheck()
    }
    pub(super) fn account_id(&self)->&str{&self.row.account_id}
}

/// Exact retained Yandex account, not arbitrary supplied identity.
pub(crate) struct SelectedYandexSlot<'a,'owner,'store>{
    source:&'a ConfiguredConnectedPollSource<'owner,'store>,
    row:&'a ConnectedPollRow,
}
impl SelectedYandexSlot<'_,'_,'_>{
    pub(super) fn recheck_scope(&self,store:&ReadStore,owner:&VerifiedConfiguredOwner<'_>)->Result<(),ConnectedOwnerPollError>{
        if !std::ptr::eq(self.source.store,store)||!std::ptr::eq(self.source.owner,owner){return Err(ConnectedOwnerPollError::ScopeMismatch);}
        self.source.recheck()
    }
    pub(super) fn account_id(&self)->&str{&self.row.account_id}
}

/// The same retained email slot, not an arbitrary account ID or grant.
pub(crate) struct SelectedEmailSlot<'a, 'owner, 'store> {
    source: &'a ConfiguredConnectedPollSource<'owner, 'store>,
    row: &'a ConnectedPollRow,
}
impl SelectedEmailSlot<'_, '_, '_> {
    pub(super) fn recheck_scope(
        &self,
        store: &ReadStore,
        owner: &VerifiedConfiguredOwner<'_>,
    ) -> Result<(), ConnectedOwnerPollError> {
        if !std::ptr::eq(self.source.store, store) || !std::ptr::eq(self.source.owner, owner) {
            return Err(ConnectedOwnerPollError::ScopeMismatch);
        }
        self.source.recheck()
    }
    pub(super) fn account_id(&self) -> &str {
        &self.row.account_id
    }
}

#[cfg(test)]
#[path = "configured_connected_poll_source_tests.rs"]
mod tests;
