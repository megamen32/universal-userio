//! Exact legacy index_rows result reduction of explicitly observed chunk
//! acknowledgements, not an index writer or provider receipt verifier.
//! The caller owns receipt validation and binding to its exact planned slice.
use std::collections::HashSet;
const CHUNKS_PER_REQUEST: u64 = 8;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ObservedStop {
    Exhausted,
    Deadline,
    FailedBatch,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct RowChunkFacts<'a> {
    pub(crate) owner: &'a str,
    pub(crate) fingerprint: &'a str,
    pub(crate) rowid: i64,
    pub(crate) planned_total: u64,
    // Already observed same-source partial progress, after legacy clamp.
    pub(crate) prior_chunks: u64,
    // Only chunks from confirmed successful batches, never attempted chunks.
    pub(crate) acknowledged_chunks: u64,
    // Chunks in the one failed batch; zero for other rows.
    pub(crate) failed_batch_chunks: u64,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum LegacyRowDisposition {
    Untouched,
    Error,
    Partial,
    Indexed,
}

#[derive(Debug, Eq, PartialEq)]
pub(crate) struct RowResult {
    pub(crate) rowid: i64,
    pub(crate) observed_chunks: u64,
    pub(crate) legacy_disposition: LegacyRowDisposition,
}

#[derive(Debug, Eq, PartialEq)]
pub(crate) struct LegacyIndexResult {
    pub(crate) rows: Vec<RowResult>,
    // Historical counter projection, not evidence that a state write happened.
    pub(crate) indexed: u64,
    pub(crate) chunks: u64,
    pub(crate) failed: u64,
    pub(crate) partial: u64,
    pub(crate) complete_through: i64,
    pub(crate) stopped: bool,
}

#[derive(Debug, Eq, PartialEq)]
pub(crate) struct IncoherentChunkFacts;

/// Rows are in exact source order. The acknowledged chunks must form a prefix
/// of the remaining plan. If the run failed, the failed chunk count must form
/// the next fixed batch, not a second acknowledged batch or an arbitrary gap.
pub(crate) fn reduce_index_result(
    owner: &str,
    fingerprint: &str,
    stop: ObservedStop,
    rows: &[RowChunkFacts<'_>],
) -> Result<LegacyIndexResult, IncoherentChunkFacts> {
    if owner.is_empty() || fingerprint.is_empty() {
        return Err(IncoherentChunkFacts);
    }
    let mut keys = HashSet::new();
    let mut ack_prefix_ended = false;
    let mut failure_prefix_ended = false;
    let mut outstanding = 0_u64;
    let mut attempted = 0_u64;
    let mut result = LegacyIndexResult {
        rows: Vec::with_capacity(rows.len()),
        indexed: 0,
        chunks: 0,
        failed: 0,
        partial: 0,
        complete_through: 0,
        stopped: stop != ObservedStop::Exhausted,
    };
    for row in rows {
        if row.owner != owner
            || row.fingerprint != fingerprint
            || !keys.insert(row.rowid)
            || row.prior_chunks > row.planned_total
        {
            return Err(IncoherentChunkFacts);
        }
        let remaining_plan = row.planned_total - row.prior_chunks;
        if row.acknowledged_chunks > remaining_plan
            || (ack_prefix_ended && row.acknowledged_chunks != 0)
        {
            return Err(IncoherentChunkFacts);
        }
        let remaining = remaining_plan - row.acknowledged_chunks;
        if remaining > 0 {
            ack_prefix_ended = true;
        }
        if row.failed_batch_chunks > remaining
            || (failure_prefix_ended && row.failed_batch_chunks != 0)
            || (stop != ObservedStop::FailedBatch && row.failed_batch_chunks != 0)
        {
            return Err(IncoherentChunkFacts);
        }
        if remaining > row.failed_batch_chunks {
            failure_prefix_ended = true;
        }
        outstanding = outstanding
            .checked_add(remaining)
            .ok_or(IncoherentChunkFacts)?;
        attempted = attempted
            .checked_add(row.failed_batch_chunks)
            .ok_or(IncoherentChunkFacts)?;
        result.chunks = result
            .chunks
            .checked_add(row.acknowledged_chunks)
            .ok_or(IncoherentChunkFacts)?;
        let observed_chunks = row.prior_chunks + row.acknowledged_chunks;
        // Exact legacy totals map gets an entry only after a successful batch.
        // A prior partial with no new acknowledgements can therefore produce
        // the historical Indexed disposition even if its planned total is
        // larger. Report this legacy behavior, not an actual indexed receipt.
        let disposition = if row.failed_batch_chunks != 0 {
            result.failed += 1;
            LegacyRowDisposition::Error
        } else if observed_chunks != 0
            && row.acknowledged_chunks != 0
            && observed_chunks < row.planned_total
        {
            result.partial += 1;
            LegacyRowDisposition::Partial
        } else if observed_chunks != 0 {
            result.indexed += 1;
            result.complete_through = result.complete_through.max(row.rowid);
            LegacyRowDisposition::Indexed
        } else {
            LegacyRowDisposition::Untouched
        };
        result.rows.push(RowResult {
            rowid: row.rowid,
            observed_chunks,
            legacy_disposition: disposition,
        });
    }
    match stop {
        ObservedStop::Exhausted if outstanding == 0 => {}
        ObservedStop::Deadline if outstanding > 0 && result.chunks % CHUNKS_PER_REQUEST == 0 => {}
        ObservedStop::FailedBatch
            if outstanding > 0
                && attempted == outstanding.min(CHUNKS_PER_REQUEST)
                && result.chunks % CHUNKS_PER_REQUEST == 0 => {}
        _ => return Err(IncoherentChunkFacts),
    }
    Ok(result)
}

#[cfg(test)]
#[path = "semantic_index_result_reduction_tests.rs"]
mod tests;
