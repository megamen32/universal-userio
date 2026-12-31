//! Dormant actual retained exact-text handler composition. The existing
//! four-route transport is not changed. No configured semantic downgrade,
//! provider access, admission expansion or index writer.
use super::{
    configured_only, unavailable, NativeReadReply, ObservedSearchCoverageConfiguration,
    PrivateCombinedReadRuntime,
};
use crate::{
    search_coverage_projection::CoverageConfiguration,
    search_private_entry::{
        handle_verified_exact_search_http, http_unavailable, PrivateExactSearchHttpReply,
        SearchDownloadCapability, VerifiedSearchResponseFacts,
    },
    search_request_params::VerifiedSearchQuery,
    AdmittedOwner,
};

fn native_reply(reply: PrivateExactSearchHttpReply) -> NativeReadReply {
    match reply {
        PrivateExactSearchHttpReply::Refused { status, body } => NativeReadReply { status, body },
        PrivateExactSearchHttpReply::Envelope { body } => NativeReadReply { status: 200, body },
    }
}

impl PrivateCombinedReadRuntime {
    /// Actual single-call private source: untrusted request fields enter the
    /// existing retained-pair principal/route gate, then actual coverage
    /// configuration observation and the existing exact HTTP handler.
    /// No public receiver calls this dormant route; no request-supplied
    /// policy, store, owner, configuration, count or clock is accepted.
    pub(in crate::read_process_startup::trusted_composition) fn serve_private_retained_exact_search(
        &self,
        method: &str,
        raw_target: &str,
        headers: &[(&str, &str)],
    ) -> NativeReadReply {
        let bound = match self.verify_private_retained_search(method, raw_target, headers) {
            Ok(bound) => bound,
            Err(reply) => return reply,
        };
        let observed = match self.observe_private_search_coverage_configuration(&bound) {
            Ok(observed) => observed,
            Err(reply) => return reply,
        };
        observed.finish_private_retained_exact_search()
    }
}

impl ObservedSearchCoverageConfiguration<'_, '_, '_> {
    /// Chained from an actual same-request admitted/config observation.
    /// The existing envelope projection remains the only response builder.
    fn finish_private_retained_exact_search(&self) -> NativeReadReply {
        let configuration = match self.rechecked_configuration() {
            Ok(configuration) => configuration,
            Err(reply) => return reply,
        };
        if !matches!(configuration, CoverageConfiguration::NotConfigured) {
            // Configured semantic coverage still requires independent
            // actual global/scope facts. Never report a complete text-only
            // response, fabricate zeros, or issue unnecessary COUNT/search
            // work when that required producer is absent.
            return native_reply(http_unavailable());
        }
        let text = match self.observe_text_coverage() {
            Ok(text) => text,
            Err(reply) => return reply,
        };
        if let Err(reply) = self.runtime.recheck_private_retained_search(self.bound) {
            return reply;
        }
        let (runtime, _policy) = self.runtime.retained_pair();
        let store = runtime.service().store();
        let verified = match configured_only(&self.bound.inner) {
            Ok(verified) => verified,
            Err(reply) => return reply,
        };
        let identity = match verified.current_identity(store) {
            Ok(identity) => identity,
            Err(_) => return unavailable(),
        };
        let Some(owner) = AdmittedOwner::from_admission(identity.user_id()) else {
            return unavailable();
        };
        let pairs = self.bound.parsed.query_pairs();
        let read = self.bound.capabilities.read;
        let download = if self.bound.capabilities.download {
            SearchDownloadCapability::Enabled
        } else {
            SearchDownloadCapability::Disabled
        };
        let reply = handle_verified_exact_search_http(
            store,
            VerifiedSearchQuery {
                owner: &owner,
                read,
                decoded_query: &pairs,
            },
            &pairs,
            Some(VerifiedSearchResponseFacts {
                store,
                owner: &owner,
                decoded_query: &pairs,
                download,
                configuration,
                text: Some(&text),
                semantic: None,
                scoped: None,
            }),
        );
        // A successful private page must still belong to the same actual
        // retained request. No stale admission becomes a returned response.
        if matches!(&reply, PrivateExactSearchHttpReply::Envelope { .. }) {
            if let Err(refusal) = self.runtime.recheck_private_retained_search(self.bound) {
                return refusal;
            }
        }
        native_reply(reply)
    }
}

#[cfg(test)]
#[path = "search_retained_exact_handler_tests.rs"]
mod tests;
