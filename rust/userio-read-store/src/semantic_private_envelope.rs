//! Dormant complete successful exact-only hybrid/semantic response source.
//! Actual same-receipt hits, matching coverage and current retained proof
//! only. No public dispatcher, provider call, fake fallback or raw getter.
use super::{
    BoundHybridExactSelection, BoundQdrantCandidateResponse, ModeUsed,
    ObservedSemanticResponseCoverage,
};
use crate::read_process_startup::trusted_composition::NativeReadReply;
use serde_json::{json, Value};

#[derive(Debug)]
pub(in super::super::super) enum SemanticEnvelopeError {
    Unsupported,
    Changed,
    Rows,
    InvalidProjection,
}

// Pure exact legacy successful-response shape. Ordinary values here are
// presentation only; the sole actual caller below supplies them from its
// retained request/coverage/current hit proof, never user parameters.
fn render_successful_semantic_envelope(
    hits: Vec<Value>,
    coverage: Value,
    mode: ModeUsed,
    model: &str,
    dimensions: usize,
    candidates: usize,
    limit: u16,
) -> Result<Value, SemanticEnvelopeError> {
    if !(1..=200).contains(&limit)
        || hits.len() > usize::from(limit)
        || model.trim().is_empty()
        || dimensions == 0
        || !coverage.get("text").is_some_and(Value::is_object)
        || !coverage.get("semantic").is_some_and(Value::is_object)
        || (hits.is_empty() || candidates == 0) && mode != ModeUsed::Text
        || hits.iter().any(|hit| {
            !matches!(
                hit.get("match_type").and_then(Value::as_str),
                Some("exact" | "semantic")
            ) || !hit.get("analysis_policy").is_some_and(Value::is_object)
        })
    {
        return Err(SemanticEnvelopeError::InvalidProjection);
    }
    let mode_used = match mode {
        ModeUsed::Text => "text",
        ModeUsed::Semantic => "semantic",
        ModeUsed::Hybrid => "hybrid",
    };
    // Mode comes from the full untruncated selected list, not the visible
    // hit kinds. A full exact page may still have mode_used=hybrid.
    Ok(json!({
        "results": hits,
        "scope": "message",
        "coverage": coverage,
        "semantic": {
            "available": true,
            "reason": "",
            "dimensions": dimensions,
            "model": model,
            "candidates": candidates,
        },
        "mode_used": mode_used,
    }))
}

impl BoundQdrantCandidateResponse<'_, '_, '_, '_, '_, '_, '_, '_, '_, '_, '_> {
    /// Actual private bounded successful response from this exact provider
    /// receipt. The hit method computes its own final snapshot and projects
    /// only the matching coverage receipt inside it. No external hit page,
    /// owner, model, dimensions, candidate count or status flag is accepted.
    /// The future orchestrator must use exact response preflight before any
    /// effects; unavailable/unconfigured/empty-query cases have no successful
    /// provider receipt and cannot be fabricated here. Consume the actual
    /// successful response and coverage/optional exact proof once, rather
    /// than allowing a stale page/coverage receipt to be replayed.
    pub(in super::super::super) fn finish_private_semantic_response(
        self,
        hybrid_exact: Option<BoundHybridExactSelection<'_, '_, '_>>,
        coverage: ObservedSemanticResponseCoverage<'_, '_, '_, '_>,
    ) -> Result<NativeReadReply, SemanticEnvelopeError> {
        let embedding = self.embedding.request.agents.tls.client.custody.embedding;
        let retained = embedding.request;
        retained
            .bound
            .require_private_exact_response_mode(retained.runtime)
            .map_err(|_| SemanticEnvelopeError::Unsupported)?;
        let batch = self
            .prepare_private_semantic_hit_batch(hybrid_exact.as_ref(), &coverage)
            .map_err(|_| SemanticEnvelopeError::Rows)?;
        let (_, parameters) = retained
            .bound
            .rechecked_metadata_inputs(retained.runtime)
            .map_err(|_| SemanticEnvelopeError::Changed)?;
        // Legacy displays the *configured* selected model, never a returned
        // response pin, endpoint, secret or provider payload field.
        let selected = &embedding.selected;
        if selected.model != retained.observed.embedding_model
            || retained.observed.embedding_dimensions.parse::<usize>().ok()
                != Some(selected.dimensions)
            || selected.batch_size != 1
        {
            return Err(SemanticEnvelopeError::Changed);
        }
        let body = render_successful_semantic_envelope(
            batch.hits,
            batch.coverage,
            batch.mode_used,
            &selected.model,
            selected.dimensions,
            batch.page.candidates.len(),
            parameters.limit,
        )?;
        // Last full retained config/namespace/credential/capability receipt
        // recheck before returning this private value. No public send.
        self.recheck().map_err(|_| SemanticEnvelopeError::Changed)?;
        Ok(NativeReadReply { status: 200, body })
    }
}

#[cfg(test)]
#[path = "semantic_private_envelope_tests.rs"]
mod tests;
