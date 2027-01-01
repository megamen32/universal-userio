//! Exact configured Telegram registry capability GET. The fixed registry
//! source, current same-store owner/account/read evidence, unique HTTP entry
//! and protected one-request token custody must all exist. This observation
//! is private; no history query, grant, route or dispatch is activated.
use super::super::{snapshot::SelectionError, RegistryEntryError};
use super::{OpaqueRegistryToken, RetainedRegistryEntry, TokenCustodyError};
use userio_core::{
    observe_registered_telegram_capability, RegisteredTelegramCapabilityObservation,
};
#[path = "telegram_registry_capability_transport.rs"]
mod capability_transport;
use capability_transport::{read_capability_once, FixedCapabilityGet};

#[path = "../../userio-core/src/registry_http_endpoint_shape.rs"]
mod endpoint_shape;
use endpoint_shape::registry_endpoint_shape;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(in super::super) enum HttpConstructorError {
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

/// A declaration from one exact retained registry entry and one completed
/// capability GET, not a history grant. Do not retain token or endpoint.
pub(in super::super) struct ObservedHistoryCapability<'entry, 'account, 'store, 'owner, 'snapshot> {
    entry: &'entry RetainedRegistryEntry<'account, 'store, 'owner, 'snapshot>,
    observation: RegisteredTelegramCapabilityObservation,
}
impl ObservedHistoryCapability<'_, '_, '_, '_, '_> {
    pub(in super::super) fn current_observation(
        &self,
    ) -> Result<RegisteredTelegramCapabilityObservation, HttpConstructorError> {
        self.entry
            .recheck_same_entry(self.entry.account, self.entry.snapshot)
            .map_err(|error| HttpConstructorError::Custody(TokenCustodyError::Entry(error)))?;
        Ok(self.observation)
    }
}

fn read_native_capability_get(
    token: &str,
    request: FixedCapabilityGet,
) -> RegisteredTelegramCapabilityObservation {
    // Fresh pinned configured endpoint, no redirects and no repeated GET on
    // unknown transport failure. No generic path, body or credentials output.
    let agent = ureq::AgentBuilder::new()
        .timeout(request.timeout)
        .redirects(0)
        .build();
    match agent
        .request(request.method, &request.url)
        .set("Content-Type", request.content_type)
        .set("Authorization", &format!("Bearer {token}"))
        .call()
    {
        Ok(response) => {
            observe_registered_telegram_capability(response.status(), response.into_reader())
        }
        Err(ureq::Error::Status(status, _)) => {
            observe_registered_telegram_capability(status, std::io::empty())
        }
        Err(ureq::Error::Transport(_)) => RegisteredTelegramCapabilityObservation::Unavailable,
    }
}

impl<'account, 'store, 'owner, 'snapshot>
    RetainedRegistryEntry<'account, 'store, 'owner, 'snapshot>
{
    /// Acquire protected token per request, then perform only the exact
    /// configured registry capability GET while the owner/account read proof
    /// remains current. A failed or stale observation cannot grant access.
    pub(in super::super) fn observe_current_history_capability<'entry>(
        &'entry self,
    ) -> Result<
        ObservedHistoryCapability<'entry, 'account, 'store, 'owner, 'snapshot>,
        HttpConstructorError,
    > {
        let config = self.prepare_fixed_http_config()?;
        let current = || {
            self.recheck_same_entry(self.account, self.snapshot)
                .map_err(|error| HttpConstructorError::Custody(TokenCustodyError::Entry(error)))
        };
        let observation = read_capability_once(config._base_endpoint, current, |request| {
            read_native_capability_get(&config._token._value, request)
        })?;
        Ok(ObservedHistoryCapability {
            entry: self,
            observation,
        })
    }
}

// The voice worker's private queue proof is not a public download operation.
#[cfg(all(target_os="linux",target_pointer_width="64",any(target_env="gnu",target_env="musl"),feature="audited-writer-sqlite",feature="raw-http-transport"))]
#[path = "configured_telegram_registry_voice_http.rs"]
mod voice_download;
