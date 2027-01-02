//! Same retained read-only Gmail registration plus exact fixed protected file
//! custody. Uses the identical maintained native-server source, not a second
//! parser or metadata policy. Still no proof of child config consumption.
use super::{GmailReaderSpecError, PreparedConfiguredGmailReader};
use userio_core::gmail_role_aliases::GmailAlias;
#[path = "../../userio-native-server/src/protected_descriptor_primitives.rs"]
mod protected_descriptor_primitives;
use protected_descriptor_primitives::{effective_owner, open_path_at, CustodyError, Identity};
#[path = "../../userio-native-server/src/gmail_account_list_custody.rs"]
mod gmail_account_list_custody;
#[path = "../../userio-native-server/src/gmail_mailbox_config_custody.rs"]
mod gmail_mailbox_config_custody;
use gmail_account_list_custody::GmailAccountListCustody;
use gmail_mailbox_config_custody::GmailMailboxConfigCustody;

pub(super) struct ProtectedMailboxSource {
    list: GmailAccountListCustody,
    mailbox: GmailMailboxConfigCustody,
    alias: GmailAlias,
}
impl ProtectedMailboxSource {
    fn select(alias: &GmailAlias, expected: &str) -> Result<Self, GmailReaderSpecError> {
        use GmailReaderSpecError::*;
        let list =
            GmailAccountListCustody::select_fixed().map_err(|_| ProtectedMailboxUnavailable)?;
        if !list
            .contains_selected_alias(alias)
            .map_err(|_| ProtectedMailboxUnavailable)?
        {
            return Err(ProtectedMailboxMismatch);
        }
        let mailbox = GmailMailboxConfigCustody::select_fixed(alias.clone())
            .map_err(|_| ProtectedMailboxUnavailable)?;
        let result = Self {
            list,
            mailbox,
            alias: alias.clone(),
        };
        result.recheck(expected)?;
        Ok(result)
    }
    pub(super) fn recheck(&self, expected: &str) -> Result<(), GmailReaderSpecError> {
        use GmailReaderSpecError::*;
        if !self
            .list
            .contains_selected_alias(&self.alias)
            .map_err(|_| ProtectedMailboxUnavailable)?
        {
            return Err(ProtectedMailboxMismatch);
        }
        if !self
            .mailbox
            .read_selected_mailbox()
            .map_err(|_| ProtectedMailboxUnavailable)?
            .matches_expected(expected)
        {
            return Err(ProtectedMailboxMismatch);
        }
        self.list
            .recheck()
            .map_err(|_| ProtectedMailboxUnavailable)?;
        self.mailbox
            .recheck()
            .map_err(|_| ProtectedMailboxUnavailable)?;
        Ok(())
    }
}
impl PreparedConfiguredGmailReader<'_, '_, '_> {
    pub(crate) fn retain_protected_mailbox(mut self) -> Result<Self, GmailReaderSpecError> {
        self.recheck()?;
        let source = ProtectedMailboxSource::select(&self.registry.alias, &self.expected_address)?;
        self.recheck()?;
        source.recheck(&self.expected_address)?;
        self.mailbox = Some(source);
        self.recheck()?;
        Ok(self)
    }
}

// Retained cursor snapshot is bound to the exact prepared reader; no raw
// cursor getter, native child invocation, writable sink or cursor proposal.
pub(crate) struct ObservedGmailPollCursor<'a, 'r, 'owner, 'store> {
    reader: &'a PreparedConfiguredGmailReader<'r, 'owner, 'store>,
    observed: crate::cursor_reads::SourceCursorSnapshot,
}
impl<'r, 'owner, 'store> PreparedConfiguredGmailReader<'r, 'owner, 'store> {
    pub(crate) fn observe_private_poll_cursor<'a>(
        &'a self,
    ) -> Result<ObservedGmailPollCursor<'a, 'r, 'owner, 'store>, GmailReaderSpecError> {
        if self.mailbox.is_none() {
            return Err(GmailReaderSpecError::ProtectedMailboxUnavailable);
        }
        self.recheck()?;
        let observed = self
            .registry
            .store
            .observe_configured_gmail_poll_cursor(self.registry.owner, &self.registry.alias)
            .map_err(|_| GmailReaderSpecError::PollCursorUnavailable)?;
        self.recheck()?;
        Ok(ObservedGmailPollCursor {
            reader: self,
            observed,
        })
    }
}
impl ObservedGmailPollCursor<'_, '_, '_, '_> {
    pub(crate) fn recheck(&self) -> Result<(), GmailReaderSpecError> {
        if self.reader.observe_private_poll_cursor()?.observed != self.observed {
            return Err(GmailReaderSpecError::Changed);
        }
        Ok(())
    }
}
