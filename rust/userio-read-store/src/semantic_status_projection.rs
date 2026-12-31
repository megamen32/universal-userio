//! Projection of already observed legacy semantic status metadata.
//! The caller must obtain coherent owner-scoped counts using the exact legacy
//! predicates. This is diagnostic information, not admission or index readiness.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct ScopedStatusCounts<'a> {
    pub(crate) owner: &'a str,
    pub(crate) fingerprint: &'a str,
    // Legacy normalized first 100 scope entries; duplicates count toward length.
    pub(crate) scope: &'a [&'a str],
    pub(crate) live: i64,
    pub(crate) indexed: i64,
    pub(crate) chunks: i64,
    pub(crate) pending: i64,
    pub(crate) errors: i64,
    pub(crate) partial: i64,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct OwnerStatusFrontier<'a> {
    pub(crate) owner: &'a str,
    pub(crate) fingerprint: &'a str,
    // None represents the legacy absent exact namespace row, not read failure.
    pub(crate) checkpoint: Option<i64>,
    // Owner-global MAX(rowid), independent of the requested conversation scope.
    pub(crate) max_rowid: i64,
}

#[derive(Debug, PartialEq)]
pub(crate) struct SemanticStatusProjection {
    pub(crate) checkpoint: i64,
    pub(crate) max_rowid: i64,
    pub(crate) live_messages: i64,
    pub(crate) indexed_messages: i64,
    pub(crate) indexed_chunks: i64,
    pub(crate) pending: i64,
    pub(crate) errors: i64,
    pub(crate) partial: i64,
    pub(crate) scope_conversations: usize,
    pub(crate) coverage_ratio: f64,
    // The historical status field alone is never authorization or readiness.
    pub(crate) legacy_complete: bool,
}

#[derive(Debug, Eq, PartialEq)]
pub(crate) struct IncoherentStatusFacts;

// Python's int/int uses correctly rounded binary64 division, including integers
// above 2^53. Round the integer quotient once rather than casting both inputs.
fn ratio_binary64(n: u64, d: u64) -> f64 {
    if n == 0 {
        return 0.0;
    }
    let n = u128::from(n);
    let d = u128::from(d);
    let mut exponent = d.leading_zeros() as i32 - n.leading_zeros() as i32;
    if if exponent >= 0 {
        n < (d << exponent)
    } else {
        (n << -exponent) < d
    } {
        exponent -= 1;
    }
    let shift = 52 - exponent;
    let (a, b) = if shift >= 0 {
        (n << shift, d)
    } else {
        (n, d << -shift)
    };
    let q = a / b;
    let r = a % b;
    let rounded = q + u128::from(r * 2 > b || (r * 2 == b && q % 2 == 1));
    (rounded as f64) * 2_f64.powi(exponent - 52)
}

fn legacy_ratio(indexed: i64, live: i64) -> f64 {
    if live == 0 {
        return 0.0;
    }
    // Decimal formatting rounds the exact binary64 value to four fractional
    // places, ties to even, as Python round(value, 4) does.
    format!("{:.4}", ratio_binary64(indexed as u64, live as u64))
        .parse()
        .expect("finite numeric format")
}

/// Both observations must be present after successful exact reads. The
/// checkpoint is namespace-specific; the max rowid is owner-global. The caller
/// must supply an already normalized scope (even repeated IDs remain).
pub(crate) fn project_status(
    owner: &str,
    fingerprint: &str,
    scope: &[&str],
    counts: Option<ScopedStatusCounts<'_>>,
    frontier: Option<OwnerStatusFrontier<'_>>,
) -> Result<SemanticStatusProjection, IncoherentStatusFacts> {
    let c = counts.ok_or(IncoherentStatusFacts)?;
    let f = frontier.ok_or(IncoherentStatusFacts)?;
    if owner.is_empty()
        || fingerprint.is_empty()
        || scope.len() > 100
        || scope.iter().any(|id| id.is_empty())
        || c.owner != owner
        || f.owner != owner
        || c.fingerprint != fingerprint
        || f.fingerprint != fingerprint
        || c.scope != scope
        || [c.live, c.indexed, c.chunks, c.pending, c.errors, c.partial]
            .iter()
            .any(|count| *count < 0)
    {
        return Err(IncoherentStatusFacts);
    }
    Ok(SemanticStatusProjection {
        checkpoint: f.checkpoint.unwrap_or(0),
        max_rowid: f.max_rowid,
        live_messages: c.live,
        indexed_messages: c.indexed,
        indexed_chunks: c.chunks,
        pending: c.pending,
        errors: c.errors,
        partial: c.partial,
        scope_conversations: scope.len(),
        coverage_ratio: legacy_ratio(c.indexed, c.live),
        legacy_complete: c.live != 0
            && c.indexed >= c.live
            && c.pending == 0
            && c.partial == 0
            && c.errors == 0,
    })
}

#[cfg(test)]
#[path = "semantic_status_projection_tests.rs"]
mod tests;
