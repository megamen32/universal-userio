//! Dormant exact configured Telegram HTTP constructor. The documented fixed
//! registry source, current same-store owner/account/read evidence, unique
//! HTTP entry and protected token custody must all exist; there is no route,
//! connector authority, transport, getter, request or admission.
use super::super::{snapshot::SelectionError, RegistryEntryError};
use super::{OpaqueRegistryToken, RetainedRegistryEntry, TokenCustodyError};

#[path = "../../userio-core/src/registry_http_endpoint_shape.rs"]
mod endpoint_shape;
use endpoint_shape::registry_endpoint_shape;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum HttpConstructorError {
    Custody(TokenCustodyError),
    InvalidEndpoint,
}

/// Private, one future request's constructor material only. No Debug, Clone,
/// serialization, getter, or request API. Must not be retained as a reusable
/// client/token because the documented file is read separately each request.
pub(super) struct PreparedHttpConfig<'entry, 'account, 'store, 'owner, 'snapshot> {
    _token: OpaqueRegistryToken<'entry, 'account, 'store, 'owner, 'snapshot>,
    _base_endpoint: &'snapshot str,
    _max_bytes: u64,
    _max_index: u64,
}

impl<'account, 'store, 'owner, 'snapshot>
    RetainedRegistryEntry<'account, 'store, 'owner, 'snapshot>
{
    pub(super) fn prepare_fixed_http_config<'entry>(
        &'entry self,
    ) -> Result<PreparedHttpConfig<'entry, 'account, 'store, 'owner, 'snapshot>, HttpConstructorError>
    {
        use HttpConstructorError::*;
        use TokenCustodyError::{AmbiguousReference, DescriptorMismatch, Entry, MissingBinding};
        self.recheck_same_entry(self.account, self.snapshot)
            .map_err(|error| Custody(Entry(error)))?;
        let identity = self
            .account
            .owner
            .current_identity(self.account.store)
            .map_err(|_| Custody(Entry(RegistryEntryError::ScopeMismatch)))?;
        // Prove the fixed process origin and exact non-overlapping file
        // reference before observing its endpoint; no file is opened here.
        self.snapshot
            .protected_token_file_reference(identity.user_id(), &self.account.row.id, self.entry)
            .map_err(|error| {
                Custody(match error {
                    SelectionError::MissingBinding => MissingBinding,
                    SelectionError::AmbiguousEntry => AmbiguousReference,
                    _ => DescriptorMismatch,
                })
            })?;
        let selected = self
            .snapshot
            .retain_exact_http_entry(identity.user_id(), &self.account.row.id, self.entry.slot)
            .map_err(|_| Custody(DescriptorMismatch))?;
        let base_endpoint = registry_endpoint_shape(selected.endpoint).ok_or(InvalidEndpoint)?;
        // This is the existing same-open, bounded protected token reader. It
        // independently rechecks source, current owner/account and identity.
        let token = self.acquire_protected_token().map_err(Custody)?;
        self.recheck_same_entry(self.account, self.snapshot)
            .map_err(|error| Custody(Entry(error)))?;
        Ok(PreparedHttpConfig {
            _token: token,
            _base_endpoint: base_endpoint,
            _max_bytes: selected.max_bytes,
            _max_index: selected.max_index,
        })
    }
}
