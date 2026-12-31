//! Ordered remaining semantic chunk ranges from explicit source metadata.
//! The caller must bind prior state and validated prefix acknowledgements to
//! the exact current source. No chunk text, digest, provider or index write.
use std::{collections::HashSet, ops::Range};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ObservedPriorState<'a> {
    Absent,
    Present {
        state: &'a str,
        source_matches: bool,
        // Existing legacy NULL chunks means zero.
        chunks: Option<i64>,
    },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct ScopedPriorState<'a> {
    pub(crate) owner: &'a str,
    pub(crate) fingerprint: &'a str,
    pub(crate) rowid: i64,
    pub(crate) state: ObservedPriorState<'a>,
}

/// Only an already verified exact prefix fact. Not a provider receipt parser
/// or authority; the eventual producer must prove current-source equality.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct PriorAcknowledgedPrefix<'a> {
    pub(crate) owner: &'a str,
    pub(crate) fingerprint: &'a str,
    pub(crate) rowid: i64,
    pub(crate) source_matches: bool,
    pub(crate) chunks: u64,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct RowResumeFacts<'a> {
    pub(crate) owner: &'a str,
    pub(crate) fingerprint: &'a str,
    pub(crate) rowid: i64,
    pub(crate) total: u64,
    // Outer None is a missing observation; absent prior state has its own enum.
    pub(crate) prior: Option<ScopedPriorState<'a>>,
    pub(crate) acknowledged: Option<PriorAcknowledgedPrefix<'a>>,
}

#[derive(Debug, Eq, PartialEq)]
pub(crate) struct ChunkRange {
    pub(crate) rowid: i64,
    pub(crate) prior_acknowledged: u64,
    pub(crate) remaining: Range<u64>,
}

#[derive(Debug, Eq, PartialEq)]
pub(crate) struct ResumePlan {
    pub(crate) rows: Vec<ChunkRange>,
    pub(crate) remaining_chunks: u64,
}

#[derive(Debug, Eq, PartialEq)]
pub(crate) struct IncoherentResumeFacts;

/// Preserve source row and ascending chunk index order without materializing
/// any chunk. Legacy resumes matching partial state after clamping the count.
/// A positive resume additionally requires an exact observed ACK prefix; a
/// partial state alone cannot establish that any write really occurred.
pub(crate) fn plan_remaining_ranges(
    owner: &str,
    fingerprint: &str,
    facts: &[RowResumeFacts<'_>],
) -> Result<ResumePlan, IncoherentResumeFacts> {
    if owner.is_empty() || fingerprint.is_empty() {
        return Err(IncoherentResumeFacts);
    }
    let mut keys = HashSet::new();
    let mut result = ResumePlan {
        rows: Vec::new(),
        remaining_chunks: 0,
    };
    for row in facts {
        if row.owner != owner || row.fingerprint != fingerprint || !keys.insert(row.rowid) {
            return Err(IncoherentResumeFacts);
        }
        // The legacy zero-chunk branch never consults prior state.
        if row.total == 0 {
            continue;
        }
        let prior = row.prior.ok_or(IncoherentResumeFacts)?;
        if prior.owner != owner || prior.fingerprint != fingerprint || prior.rowid != row.rowid {
            return Err(IncoherentResumeFacts);
        }
        let already = match prior.state {
            ObservedPriorState::Present {
                state: "partial",
                source_matches: true,
                chunks,
            } => (chunks.unwrap_or(0).max(0) as u64).min(row.total),
            _ => 0,
        };
        if let Some(ack) = row.acknowledged {
            if ack.owner != owner || ack.fingerprint != fingerprint || ack.rowid != row.rowid {
                return Err(IncoherentResumeFacts);
            }
        }
        if already > 0 {
            let ack = row.acknowledged.ok_or(IncoherentResumeFacts)?;
            if !ack.source_matches || ack.chunks != already {
                return Err(IncoherentResumeFacts);
            }
        }
        result.remaining_chunks = result
            .remaining_chunks
            .checked_add(row.total - already)
            .ok_or(IncoherentResumeFacts)?;
        result.rows.push(ChunkRange {
            rowid: row.rowid,
            prior_acknowledged: already,
            remaining: already..row.total,
        });
    }
    Ok(result)
}

#[cfg(test)]
#[path = "semantic_chunk_resume_plan_tests.rs"]
mod tests;
