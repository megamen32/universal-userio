//! Pure legacy semantic backfill candidate ordering, budget and result merge.
//! Already trusted coherent same-owner/namespace metadata only, no body,
//! model, vector, queue, checkpoint write, permission or activation.
use std::collections::HashSet;

const MAX_CHUNK_ROWS: i64 = 400;
const PRIORITY_LIMIT: usize = 100;

#[derive(Clone, Copy, Debug)]
pub(crate) struct BackfillMessageMetadata<'a> {
    pub(crate) owner: &'a str,
    pub(crate) conversation_id: &'a str,
    pub(crate) rowid: i64,
    pub(crate) deleted: bool,
    // Existing SQL predicate length(trim(coalesce(body,'')))>0, not Python
    // whitespace truthiness. The trusted producer provides this fact only.
    pub(crate) has_sql_nonblank_body: bool,
}
#[derive(Clone, Copy, Debug)]
pub(crate) struct BackfillStateMetadata<'a> {
    pub(crate) owner: &'a str,
    pub(crate) fingerprint: &'a str,
    pub(crate) message_rowid: i64,
    pub(crate) state: &'a str,
}

#[derive(Debug, Eq, PartialEq)]
pub(crate) struct IncoherentBackfillFacts;

#[derive(Debug)]
pub(crate) struct PriorityBackfillPlan<'a> {
    owner: &'a str,
    fingerprint: &'a str,
    checkpoint: i64,
    limit: usize,
    rows: Vec<i64>,
}
impl PriorityBackfillPlan<'_> {
    pub(crate) fn rowids(&self) -> &[i64] {
        &self.rows
    }
}

fn python_strip(raw: &str) -> &str {
    raw.trim_matches(|c: char| c.is_whitespace() || matches!(c, '\u{1c}'..='\u{1f}'))
}

fn validate_messages(
    owner: &str,
    rows: &[BackfillMessageMetadata<'_>],
) -> Result<(), IncoherentBackfillFacts> {
    let mut keys = HashSet::new();
    if rows
        .iter()
        .any(|r| r.owner != owner || !keys.insert(r.rowid))
    {
        return Err(IncoherentBackfillFacts);
    }
    Ok(())
}

/// The existing first-100 nonblank priority IDs (duplicates do not change
/// SQL IN membership), owner scope, not-deleted/nonblank SQL metadata and
/// not-indexed exclusion. Candidate IDs are ordered by rowid and bounded.
/// This assumes an exact trusted scope/checkpoint observation; does not
/// create a namespace or authorize an indexing call.
pub(crate) fn plan_priority_backfill<'a>(
    owner: &'a str,
    fingerprint: &'a str,
    checkpoint: i64,
    requested_limit: i64,
    priority_ids: &[&str],
    messages: &[BackfillMessageMetadata<'_>],
    indexed_state: &[BackfillStateMetadata<'_>],
) -> Result<PriorityBackfillPlan<'a>, IncoherentBackfillFacts> {
    if owner.is_empty() || fingerprint.is_empty() {
        return Err(IncoherentBackfillFacts);
    }
    validate_messages(owner, messages)?;
    let mut state_keys = HashSet::new();
    let mut indexed = HashSet::new();
    for state in indexed_state {
        if state.owner != owner
            || state.fingerprint != fingerprint
            || !state_keys.insert(state.message_rowid)
        {
            return Err(IncoherentBackfillFacts);
        }
        if state.state == "indexed" {
            indexed.insert(state.message_rowid);
        }
    }
    let priority: HashSet<_> = priority_ids
        .iter()
        .map(|id| python_strip(id))
        .filter(|id| !id.is_empty())
        .take(PRIORITY_LIMIT)
        .collect();
    let limit = requested_limit.clamp(1, MAX_CHUNK_ROWS) as usize;
    let mut rows: Vec<i64> = messages
        .iter()
        .filter(|row| {
            !row.deleted
                && row.has_sql_nonblank_body
                && priority.contains(row.conversation_id)
                && !indexed.contains(&row.rowid)
        })
        .map(|r| r.rowid)
        .collect();
    rows.sort_unstable();
    rows.truncate(limit);
    Ok(PriorityBackfillPlan {
        owner,
        fingerprint,
        checkpoint,
        limit,
        rows,
    })
}

/// The explicit observed result from a separate existing indexing attempt.
/// These are observations only, never inferred successful writes.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct ObservedIndexResult<'a> {
    pub(crate) owner: &'a str,
    pub(crate) fingerprint: &'a str,
    pub(crate) indexed: u64,
    pub(crate) chunks: u64,
    pub(crate) failed: u64,
    pub(crate) partial: u64,
    pub(crate) complete_through: i64,
    pub(crate) stopped: bool,
}

fn validate_result(
    owner: &str,
    fingerprint: &str,
    rows: &[i64],
    result: &ObservedIndexResult<'_>,
) -> Result<(), IncoherentBackfillFacts> {
    if result.owner != owner
        || result.fingerprint != fingerprint
        || result.indexed > rows.len() as u64
        || result.failed > rows.len() as u64
        || result.partial > rows.len() as u64
        || result.complete_through < 0
        || (result.complete_through != 0
            && (!rows.contains(&result.complete_through) || result.indexed == 0))
    {
        return Err(IncoherentBackfillFacts);
    }
    Ok(())
}

#[derive(Debug)]
pub(crate) struct TailBackfillPlan<'a> {
    owner: &'a str,
    fingerprint: &'a str,
    priority: Option<ObservedIndexResult<'a>>,
    priority_indexed: u64,
    remaining: usize,
    rows: Vec<i64>,
}
impl TailBackfillPlan<'_> {
    pub(crate) fn rowids(&self) -> &[i64] {
        &self.rows
    }
    pub(crate) fn remaining(&self) -> usize {
        self.remaining
    }
}

/// Budget is based on actual observed priority indexed count, not the
/// proposed row count. The tail uses a fresh owner-scoped metadata snapshot
/// above the original checkpoint, not a fictional advanced checkpoint.
/// Exact legacy tail does not exclude indexed/priority rows.
pub(crate) fn plan_tail_backfill<'a>(
    priority: &PriorityBackfillPlan<'a>,
    observed_priority: Option<ObservedIndexResult<'a>>,
    tail_messages: &[BackfillMessageMetadata<'_>],
) -> Result<TailBackfillPlan<'a>, IncoherentBackfillFacts> {
    let done = match observed_priority {
        Some(result) if !priority.rows.is_empty() => {
            validate_result(
                priority.owner,
                priority.fingerprint,
                &priority.rows,
                &result,
            )?;
            result.indexed
        }
        None if priority.rows.is_empty() => 0,
        _ => return Err(IncoherentBackfillFacts),
    };
    let remaining = priority.limit - done as usize;
    if remaining == 0 && !tail_messages.is_empty() {
        // Legacy does not perform a tail read if the budget is exhausted.
        return Err(IncoherentBackfillFacts);
    }
    validate_messages(priority.owner, tail_messages)?;
    let mut rows: Vec<i64> = tail_messages
        .iter()
        .filter(|r| r.rowid > priority.checkpoint && !r.deleted && r.has_sql_nonblank_body)
        .map(|r| r.rowid)
        .collect();
    rows.sort_unstable();
    rows.truncate(remaining);
    Ok(TailBackfillPlan {
        owner: priority.owner,
        fingerprint: priority.fingerprint,
        priority: observed_priority,
        priority_indexed: done,
        remaining,
        rows,
    })
}

#[derive(Debug, Eq, PartialEq)]
pub(crate) struct LegacyBackfillReport {
    pub(crate) indexed: u64,
    pub(crate) chunks: u64,
    pub(crate) failed: u64,
    pub(crate) partial: u64,
    pub(crate) stopped: bool,
    pub(crate) complete_through: Option<i64>,
    pub(crate) priority_indexed: u64,
}

/// Exact existing backfill_step counters, not a checkpoint or readiness
/// result. Legacy uses the tail's stopped/complete_through; when priority
/// alone exhausts budget, the legacy response resets the other counters and
/// omits complete_through. Observe that behavior without inventing success.
pub(crate) fn merge_backfill_observations(
    plan: &TailBackfillPlan<'_>,
    observed_tail: Option<ObservedIndexResult<'_>>,
) -> Result<LegacyBackfillReport, IncoherentBackfillFacts> {
    if plan.remaining == 0 {
        if observed_tail.is_some() {
            return Err(IncoherentBackfillFacts);
        }
        return Ok(LegacyBackfillReport {
            indexed: 0,
            chunks: 0,
            failed: 0,
            partial: 0,
            stopped: false,
            complete_through: None,
            priority_indexed: plan.priority_indexed,
        });
    }
    let tail = observed_tail.ok_or(IncoherentBackfillFacts)?;
    validate_result(plan.owner, plan.fingerprint, &plan.rows, &tail)?;
    let add = |a: u64, b: u64| a.checked_add(b).ok_or(IncoherentBackfillFacts);
    let p = plan.priority;
    Ok(LegacyBackfillReport {
        indexed: add(p.map_or(0, |r| r.indexed), tail.indexed)?,
        chunks: add(p.map_or(0, |r| r.chunks), tail.chunks)?,
        failed: add(p.map_or(0, |r| r.failed), tail.failed)?,
        partial: add(p.map_or(0, |r| r.partial), tail.partial)?,
        stopped: tail.stopped,
        complete_through: Some(tail.complete_through),
        priority_indexed: plan.priority_indexed,
    })
}

#[cfg(test)]
#[path = "semantic_backfill_batch_plan_tests.rs"]
mod tests;
