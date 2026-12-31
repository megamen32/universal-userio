//! Private retention of the two existing process configuration selections.
//! Neither selection nor the pair proves runtime deployment custody, owner
//! identity, credentials, capability, request admission or readiness.
//! No DB/file open, listener, public accessors, or startup activation.
use super::{read_current_process_startup, ProcessSelectedReadStartup};
use crate::{
    auth_startup_config::{
        select_current_process_auth_startup, AuthStartupError, SelectedAuthStartup,
    },
    read_startup_config::{ReadDependencyState, ReadStartupError},
};

#[derive(Debug)]
pub(super) enum CombinedStartupSelectionError {
    Read(ReadStartupError),
    Auth(AuthStartupError),
    InboundUnproved,
}

/// Keep these original selected types together without cloning, replacing or
/// serializing either. No caller-supplied path, owner or credential fields.
pub(super) struct ProcessSelectedReadAndAuth {
    read: ProcessSelectedReadStartup,
    auth: SelectedAuthStartup,
}

impl ProcessSelectedReadAndAuth {
    /// A future receiver within this startup module can borrow only the two
    /// retained original selections. These are configuration facts, not proof.
    pub(super) fn selected_pair(&self) -> (&ProcessSelectedReadStartup, &SelectedAuthStartup) {
        (&self.read, &self.auth)
    }

    pub(super) fn dependency_state(&self) -> ReadDependencyState {
        // Selecting auth configuration does not alter the existing read-only
        // dependency state or enable even a single request.
        self.read.dependency_state()
    }
}

fn select_from(
    select_read: impl FnOnce() -> Result<ProcessSelectedReadStartup, ReadStartupError>,
    select_auth: impl FnOnce() -> Result<SelectedAuthStartup, AuthStartupError>,
) -> Result<ProcessSelectedReadAndAuth, CombinedStartupSelectionError> {
    // Match the existing legacy process sequencing: store configuration
    // selected before HTTP authentication configuration. Never open a store.
    let read = select_read().map_err(CombinedStartupSelectionError::Read)?;
    let auth = select_auth().map_err(CombinedStartupSelectionError::Auth)?;
    // Only the already-supported empty inbound configuration subset can be
    // retained for future configured metadata use. Nonempty is not proof.
    if auth.empty_inbound_registration_witness().is_none() {
        return Err(CombinedStartupSelectionError::InboundUnproved);
    }
    Ok(ProcessSelectedReadAndAuth { read, auth })
}

/// Source-only private selector. Not wired to the native bootstrap, listener
/// or any request path. It reads through the original exact process adapters,
/// never a caller-provided environment, and remains unverified.
pub(super) fn select_current_process_read_and_auth_startup(
) -> Result<ProcessSelectedReadAndAuth, CombinedStartupSelectionError> {
    select_from(
        read_current_process_startup,
        select_current_process_auth_startup,
    )
}

#[cfg(unix)]
#[path = "read_combined_runtime_custody.rs"]
pub(super) mod combined_runtime;

// Fixture-only reuse of the exact selected-pair constructor.
#[cfg(test)]
pub(super) fn fictional_pair(
    read: ProcessSelectedReadStartup,
    auth: SelectedAuthStartup,
) -> Result<ProcessSelectedReadAndAuth, CombinedStartupSelectionError> {
    select_from(|| Ok(read), || Ok(auth))
}

#[cfg(test)]
#[path = "read_combined_startup_selection_tests.rs"]
mod tests;
