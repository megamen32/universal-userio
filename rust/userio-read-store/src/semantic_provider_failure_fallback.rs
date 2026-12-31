//! Only actual same-request attempted provider failures with exact legacy
//! reasons can use this fallback. Unknown/local proof failures do not
//! become successful empty provider results. No retry or route activation.
use super::qdrant_post::QdrantPostError;
use super::{
    refused, BoundEmbeddingPostReceipt, BoundEmbeddingRequestShape, EmbeddingPostError,
    NativeReadReply, SemanticMessageMode,
};
use crate::{
    read_process_startup::trusted_composition::configured_search_admission::{
        configured_semantic_admission::BoundHybridExactSelection,
        coverage_configuration::semantic_query_request::semantic_coverage_observation::ObservedSemanticResponseCoverage,
    },
    AdmittedOwner,
};
use serde_json::json;
use userio_core::{
    semantic_embedding_response::EmbeddingResponseError,
    semantic_qdrant_response::QdrantSearchError,
};
use userio_provider_http::semantic_endpoint_contract::SemanticHttpShapeError;

// This module's closed reason type cannot be supplied by a caller or
// provider payload. Deliberately omit conflated conservative parser errors:
// a native rejection alone is not proof of an exact Python reason.
struct KnownProviderFailure(String);

fn embedding_failure_reason(error: EmbeddingPostError) -> Option<KnownProviderFailure> {
    use EmbeddingPostError::{Http, Response};
    use SemanticHttpShapeError::{EmbeddingsHttp, EmbeddingsUnreachable};
    let reason = match error {
        Http(EmbeddingsHttp(status)) if (400..=599).contains(&status) => {
            format!("embeddings http {status}")
        }
        Http(EmbeddingsUnreachable) => "embeddings unreachable".to_owned(),
        Response(EmbeddingResponseError::IdentityMismatch) => {
            "embedding response identity mismatch".to_owned()
        }
        Response(EmbeddingResponseError::IncompleteBatch) => {
            "embeddings returned an incomplete batch".to_owned()
        }
        _ => return None,
    };
    Some(KnownProviderFailure(reason))
}

fn qdrant_failure_reason(error: QdrantPostError) -> Option<KnownProviderFailure> {
    use QdrantPostError::{Http, Response};
    use SemanticHttpShapeError::{QdrantHttp, QdrantResponseTooLarge, QdrantUnreachable};
    let reason = match error {
        // Legacy accepts 200/201/404 at generic decoder level; search
        // itself refuses every status other than 200.
        Http(QdrantHttp(status))
            if ((202..300).contains(&status) || (400..=599).contains(&status)) && status != 404 =>
        {
            format!("qdrant http {status}")
        }
        Response(QdrantSearchError::Http(status @ (201 | 404))) => format!("qdrant http {status}"),
        Http(QdrantUnreachable) => "qdrant unreachable".to_owned(),
        Http(QdrantResponseTooLarge) => "qdrant response exceeds limit".to_owned(),
        _ => return None,
    };
    Some(KnownProviderFailure(reason))
}

fn unavailable() -> NativeReadReply {
    refused(503, "search unavailable")
}

impl BoundEmbeddingRequestShape<'_, '_, '_, '_, '_, '_, '_, '_, '_> {
    // Sole dormant orchestrator caller passes the immediate actual error
    // from this request's own embedding effect. No local/preflight failure
    // or unattempted shape can produce a fallback.
    pub(super) fn finish_private_embedding_failure(
        &self,
        error: EmbeddingPostError,
        hybrid_exact: Option<BoundHybridExactSelection<'_, '_, '_>>,
        coverage: ObservedSemanticResponseCoverage<'_, '_, '_, '_>,
    ) -> Result<NativeReadReply, NativeReadReply> {
        if !self.attempted.get() {
            return Err(unavailable());
        }
        let reason = embedding_failure_reason(error).ok_or_else(unavailable)?;
        self.finish_known_provider_failure(reason, hybrid_exact, coverage)
    }

    fn finish_known_provider_failure(
        &self,
        reason: KnownProviderFailure,
        hybrid_exact: Option<BoundHybridExactSelection<'_, '_, '_>>,
        coverage: ObservedSemanticResponseCoverage<'_, '_, '_, '_>,
    ) -> Result<NativeReadReply, NativeReadReply> {
        // The actual runner can return early on a wire error. Recheck full
        // current endpoint/opaque credentials/CA/shape before *any* fallback.
        self.recheck().map_err(|_| unavailable())?;
        let retained = self.agents.tls.client.custody.embedding.request;
        retained
            .bound
            .require_private_exact_response_mode(retained.runtime)?;
        let (handle, _) = retained.runtime.retained_pair();
        let store = handle.service().store();
        let snapshot = store
            .connection
            .unchecked_transaction()
            .map_err(|_| unavailable())?;
        retained
            .recheck_private_query_snapshot(&snapshot)
            .map_err(|_| unavailable())?;
        let (verified, params) = retained
            .bound
            .rechecked_snapshot_verified_owner(retained.runtime, &snapshot)?;
        let identity = verified
            .current_identity(store)
            .map_err(|_| unavailable())?;
        let owner = AdmittedOwner::from_admission(identity.user_id()).ok_or_else(unavailable)?;
        let scope: Vec<_> = params.conversation_ids.iter().map(String::as_str).collect();
        let coverage = coverage
            .project_coverage(retained, &owner, &scope)
            .map_err(|_| unavailable())?;
        let hits = match (params.mode, hybrid_exact.as_ref()) {
            (SemanticMessageMode::Semantic, None) => Vec::new(),
            (SemanticMessageMode::Hybrid, Some(exact)) => exact
                .project_rechecked_current_exact_hits(
                    retained.runtime,
                    retained.bound,
                    &snapshot,
                    &owner,
                )?,
            _ => return Err(unavailable()),
        };
        if hits.len() > usize::from(params.limit) {
            return Err(unavailable());
        }
        retained
            .recheck_private_query_snapshot(&snapshot)
            .map_err(|_| unavailable())?;
        snapshot.rollback().map_err(|_| unavailable())?;
        self.recheck().map_err(|_| unavailable())?;
        Ok(NativeReadReply {
            status: 200,
            body: json!({
                "results":hits, "scope":"message", "coverage":coverage,
                "semantic":{"available":false,"reason":reason.0}, "mode_used":"text",
            }),
        })
    }
}

impl BoundEmbeddingPostReceipt<'_, '_, '_, '_, '_, '_, '_, '_, '_, '_> {
    pub(super) fn finish_private_qdrant_failure(
        &self,
        error: QdrantPostError,
        hybrid_exact: Option<BoundHybridExactSelection<'_, '_, '_>>,
        coverage: ObservedSemanticResponseCoverage<'_, '_, '_, '_>,
    ) -> Result<NativeReadReply, NativeReadReply> {
        // Must be that same embedding receipt's actual Qdrant attempt.
        // In particular a nonempty key or unverified transport is not an
        // observed provider HTTP failure and may not trigger a fallback.
        if !self.qdrant_attempted.get() {
            return Err(unavailable());
        }
        let reason = qdrant_failure_reason(error).ok_or_else(unavailable)?;
        self.recheck().map_err(|_| unavailable())?;
        self.request
            .finish_known_provider_failure(reason, hybrid_exact, coverage)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_known_provider_reasons_and_local_refusals() {
        use EmbeddingPostError::{Http, Response};
        use EmbeddingResponseError::*;
        use SemanticHttpShapeError::*;
        for (error, expected) in [
            (Http(EmbeddingsHttp(429)), "embeddings http 429"),
            (Http(EmbeddingsUnreachable), "embeddings unreachable"),
            (
                Response(IdentityMismatch),
                "embedding response identity mismatch",
            ),
            (
                Response(IncompleteBatch),
                "embeddings returned an incomplete batch",
            ),
        ] {
            assert_eq!(embedding_failure_reason(error).unwrap().0, expected);
        }
        for error in [
            Http(RedirectRefused),
            Http(EmbeddingResponseTooLarge),
            Response(InvalidNumeric),
            Response(DimensionMismatch),
            Response(MalformedResponse),
            EmbeddingPostError::AlreadyAttempted,
            EmbeddingPostError::Changed,
            EmbeddingPostError::Unavailable,
        ] {
            assert!(embedding_failure_reason(error).is_none());
        }
        for (error, expected) in [
            (QdrantPostError::Http(QdrantHttp(503)), "qdrant http 503"),
            (
                QdrantPostError::Response(QdrantSearchError::Http(201)),
                "qdrant http 201",
            ),
            (
                QdrantPostError::Response(QdrantSearchError::Http(404)),
                "qdrant http 404",
            ),
            (
                QdrantPostError::Http(QdrantUnreachable),
                "qdrant unreachable",
            ),
            (
                QdrantPostError::Http(QdrantResponseTooLarge),
                "qdrant response exceeds limit",
            ),
        ] {
            assert_eq!(qdrant_failure_reason(error).unwrap().0, expected);
        }
        for error in [
            QdrantPostError::Http(RedirectRefused),
            QdrantPostError::Http(InvalidQdrantResponse),
            QdrantPostError::Response(QdrantSearchError::InvalidResponse),
            QdrantPostError::ApiKeyRedactionUnavailable,
            QdrantPostError::AlreadyAttempted,
            QdrantPostError::Changed,
            QdrantPostError::Unavailable,
        ] {
            assert!(qdrant_failure_reason(error).is_none());
        }
    }
}
