//! Exact private single-call composition of the retained readonly/auth pair.
//! There is no public receiver, new admission, externally supplied owner,
//! ticket, or capability. The binary transport remains separately unactivated.
use super::{unavailable, NativeReadReply};
use crate::read_process_startup::combined_selection::combined_runtime::PrivateCombinedReadRuntime;
use std::time::{SystemTime, UNIX_EPOCH};

impl PrivateCombinedReadRuntime {
    /// Future same-crate ordinary configured metadata receiver only. The
    /// method, target, and ordered header facts are untrusted parser input.
    /// No request-supplied clock, policy, runtime, principal, owner or grant.
    /// This does not bind or expose a cross-crate/public transport.
    pub(in super::super::super) fn serve_private_configured_request(
        &self,
        method: &str,
        raw_target: &str,
        headers: &[(&str, &str)],
    ) -> NativeReadReply {
        let Ok(elapsed) = SystemTime::now().duration_since(UNIX_EPOCH) else {
            return unavailable();
        };
        self.serve_private_configured_request_at(method, raw_target, headers, elapsed.as_secs_f64())
    }

    fn serve_private_configured_request_at(
        &self,
        method: &str,
        raw_target: &str,
        headers: &[(&str, &str)],
        now: f64,
    ) -> NativeReadReply {
        let (runtime, policy) = self.retained_pair();
        // Keep the existing positive credential verification, closed exact
        // private five-route target, same-store identity and capability checks. A
        // refusal is returned unchanged and never converted into a ticket.
        match runtime.verify_private_configured_metadata(policy, method, raw_target, headers, now) {
            Ok(bound) => runtime.serve_private_configured_metadata(bound),
            Err(reply) => reply,
        }
    }
}

#[cfg(test)]
#[path = "read_combined_configured_dispatch_tests.rs"]
mod tests;
