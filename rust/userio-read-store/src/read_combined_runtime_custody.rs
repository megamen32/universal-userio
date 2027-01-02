//! Keep the existing read-only opened runtime and its original selected
//! auth configuration in one private owner, with no request or route API.
//! Source-only; existing public bootstrap does not call this composition.
use super::ProcessSelectedReadAndAuth;
use crate::{
    auth_startup_config::SelectedAuthStartup,
    read_process_startup::trusted_composition::NativeReadRuntimeHandle,
    read_startup_config::ReadDependencyState,
};

pub(in super::super) struct PrivateCombinedReadRuntime {
    runtime: NativeReadRuntimeHandle,
    auth: SelectedAuthStartup,
}

impl PrivateCombinedReadRuntime {
    /// Borrow the two original retained facts together; configuration is
    /// not verified owner identity, admission or a readiness signal.
    pub(in super::super) fn retained_pair(
        &self,
    ) -> (&NativeReadRuntimeHandle, &SelectedAuthStartup) {
        (&self.runtime, &self.auth)
    }

    pub(in super::super) fn dependency_state(&self) -> ReadDependencyState {
        ReadDependencyState::Unverified
    }
}

impl ProcessSelectedReadAndAuth {
    /// Consume the selected pair, reuse the existing exact read-only opener
    /// (which delegates to compose_process_read_runtime), and retain only the
    /// same selected auth configuration. Failure drops both; no replacement
    /// path, writer, caller identity, fallback or new open operation.
    pub(in super::super) fn open_combined_read_runtime(
        self,
    ) -> Result<PrivateCombinedReadRuntime, &'static str> {
        let ProcessSelectedReadAndAuth { read, auth } = self;
        let runtime = read.open_read_runtime()?;
        Ok(PrivateCombinedReadRuntime { runtime, auth })
    }
}

#[cfg(test)]
#[path = "read_combined_runtime_custody_tests.rs"]
mod tests;
