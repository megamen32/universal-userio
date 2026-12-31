//! Exact selected existing personal MAX user/account reference. Retained
//! scheduler slot is not send or ingress authority. No provider call here.
use super::{configured_connected_poll_source::SelectedMaxSlot, VerifiedConfiguredOwner};
use crate::ReadStore;
use rusqlite::params;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum MaxPollError {
    MissingBinding,
    Incompatible,
    Changed,
}
type Error = MaxPollError;
#[derive(Eq, PartialEq)]
struct MaxRow {
    user_id: String,
    account_id: String,
    max_user_id: String,
    reference: String,
}

fn observe(
    store: &ReadStore,
    owner: &VerifiedConfiguredOwner<'_>,
    slot: &SelectedMaxSlot<'_, '_, '_>,
) -> Result<MaxRow, Error> {
    slot.recheck_scope(store, owner)
        .map_err(|_| Error::Changed)?;
    let identity = owner
        .current_identity(store)
        .map_err(|_| Error::MissingBinding)?;
    let mut statement = store.connection.prepare("SELECT user_id,id,provider,can_read,enabled,credential_ref FROM main.provider_accounts WHERE user_id=?1 COLLATE BINARY AND id=?2 COLLATE BINARY LIMIT 2").map_err(|_| Error::MissingBinding)?;
    let mut rows = statement
        .query(params![identity.user_id(), slot.account_id()])
        .map_err(|_| Error::MissingBinding)?;
    let row = rows
        .next()
        .map_err(|_| Error::Changed)?
        .ok_or(Error::MissingBinding)?;
    let user_id: String = row.get(0).map_err(|_| Error::Incompatible)?;
    let account_id: String = row.get(1).map_err(|_| Error::Incompatible)?;
    let provider: String = row.get(2).map_err(|_| Error::Incompatible)?;
    let read: i64 = row.get(3).map_err(|_| Error::Incompatible)?;
    let enabled: i64 = row.get(4).map_err(|_| Error::Incompatible)?;
    let reference: String = row.get(5).map_err(|_| Error::Incompatible)?;
    let max_user_id = account_id
        .strip_prefix("max:")
        .filter(|s| {
            s.parse::<i128>()
                .is_ok_and(|n| n > 0 && n.to_string() == *s)
        })
        .ok_or(Error::Incompatible)?
        .to_owned();
    let valid_reference = reference.strip_prefix("connector:").is_some_and(|s| {
        (24..=64).contains(&s.len())
            && s.bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
    });
    if user_id != identity.user_id()
        || account_id != slot.account_id()
        || provider != "max"
        || read != 1
        || enabled != 1
        || !valid_reference
        || rows.next().map_err(|_| Error::Changed)?.is_some()
    {
        return Err(Error::Incompatible);
    }
    drop(rows);
    drop(statement);
    slot.recheck_scope(store, owner)
        .map_err(|_| Error::Changed)?;
    Ok(MaxRow {
        user_id,
        account_id,
        max_user_id,
        reference,
    })
}

pub(crate) struct RetainedMaxPoll<'a, 'owner, 'store> {
    store: &'store ReadStore,
    owner: &'owner VerifiedConfiguredOwner<'store>,
    slot: SelectedMaxSlot<'a, 'owner, 'store>,
    row: MaxRow,
}
pub(crate) fn retain_selected_max<'a, 'owner, 'store>(
    store: &'store ReadStore,
    owner: &'owner VerifiedConfiguredOwner<'store>,
    slot: SelectedMaxSlot<'a, 'owner, 'store>,
) -> Result<RetainedMaxPoll<'a, 'owner, 'store>, Error> {
    let row = observe(store, owner, &slot)?;
    Ok(RetainedMaxPoll {
        store,
        owner,
        slot,
        row,
    })
}
impl RetainedMaxPoll<'_, '_, '_> {
    /// Exact existing personal poll preference; no cursor update or grant.
    pub(crate) fn read_personal_cursor(&self, peer: i64) -> Result<Option<String>, Error> {
        self.recheck()?;
        let key = format!("max-personal:{}:{}", self.row.account_id, peer);
        let mut statement=self.store.connection.prepare("SELECT value FROM main.user_preferences WHERE user_id=?1 COLLATE BINARY AND key=?2 COLLATE BINARY LIMIT 2").map_err(|_|Error::MissingBinding)?;
        let mut rows = statement
            .query(params![self.row.user_id, key])
            .map_err(|_| Error::MissingBinding)?;
        let first = rows
            .next()
            .map_err(|_| Error::Changed)?
            .map(|row| row.get::<_, String>(0).map_err(|_| Error::Incompatible))
            .transpose()?;
        if rows.next().map_err(|_| Error::Changed)?.is_some() {
            return Err(Error::Incompatible);
        }
        drop(rows);
        drop(statement);
        self.recheck()?;
        Ok(first)
    }

    /// Held SQL message-row effect for a selected peer. The private
    /// normalized provider observation calls this after its own receipt
    /// recheck; no cursor/ACK or external route is returned.
    fn stage_selected_message_rows(
        &self,tx:&mut rusqlite::Transaction<'_>,peer:i64,
        rows:&[super::configured_inbound_write::InboundMessageRow<'_>],
    )->Result<super::configured_inbound_write::StagedMessageRows,super::configured_inbound_write::InboundWriteError>{
        use super::configured_inbound_write::{stage_message_ingress_checked,SelectedIngressAccount,InboundWriteError};
        self.recheck().map_err(|_|InboundWriteError::Scope)?;
        let peer=peer.to_string();
        stage_message_ingress_checked(tx,self.store,self.owner,SelectedIngressAccount::Max{
            account_ref:&self.row.account_id,credential_ref:&self.row.reference,peer_id:&peer
        },rows, |_|self.recheck().map_err(|_|InboundWriteError::Scope))
    }

    pub(crate) fn recheck(&self) -> Result<(), Error> {
        if observe(self.store, self.owner, &self.slot)? != self.row {
            return Err(Error::Changed);
        }
        Ok(())
    }
}

#[cfg(all(target_os = "linux", feature = "max-native-provider-config"))]
#[path = "configured_max_vault_source.rs"]
#[allow(dead_code)]
mod configured_max_vault_source;
