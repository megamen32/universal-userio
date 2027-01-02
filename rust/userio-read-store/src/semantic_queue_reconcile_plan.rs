//! Pure legacy semantic drain-queue decisions, not a queue or vector writer.
//! The caller must provide complete, coherent, already trusted scoped facts.
//! No namespace selection, body access, model, provider or admission.
use std::collections::{HashMap, HashSet};

const MAX_CHUNK_ROWS: i64 = 400;

#[derive(Clone, Copy, Debug)]
pub(crate) struct LiveRowMetadata<'a> {
    pub(crate) owner: &'a str,
    pub(crate) rowid: i64,
    pub(crate) deleted: bool,
    // Legacy Python truthiness of the stored TEXT: non-empty, not trimmed.
    pub(crate) nonempty_body: bool,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct QueueHintMetadata<'a> {
    pub(crate) owner: &'a str,
    pub(crate) fingerprint: &'a str,
    pub(crate) rowid: i64,
    pub(crate) operation: &'a str,
    pub(crate) revision: i64,
    pub(crate) created_at: f64,
    pub(crate) live: Option<LiveRowMetadata<'a>>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Eligibility {
    Upsert,
    ReconcileNonUpsert,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct PendingHint {
    pub(crate) rowid: i64,
    pub(crate) revision: i64,
    pub(crate) eligibility: Eligibility,
}

#[derive(Debug)]
pub(crate) struct QueueBatch<'a> {
    owner: &'a str,
    fingerprint: &'a str,
    pending: Vec<PendingHint>,
}

impl QueueBatch<'_> {
    pub(crate) fn pending(&self) -> &[PendingHint] {
        &self.pending
    }
}

#[derive(Debug, Eq, PartialEq)]
pub(crate) struct IncoherentQueueFacts;

/// Preserve exact drain_queue order and limit. The supplied facts represent
/// the complete scoped pending candidates (or the exact bounded SQL result
/// using the same order/limit) and the existing owner-bound LEFT JOIN. A
/// foreign row, duplicate key or malformed timestamp is not an eligible row.
pub(crate) fn plan_queue_batch<'a>(
    owner: &'a str,
    fingerprint: &'a str,
    requested_limit: i64,
    rows: &[QueueHintMetadata<'_>],
) -> Result<QueueBatch<'a>, IncoherentQueueFacts> {
    if owner.is_empty() || fingerprint.is_empty() {
        return Err(IncoherentQueueFacts);
    }
    let mut keys = HashSet::new();
    for row in rows {
        if row.owner != owner
            || row.fingerprint != fingerprint
            || !row.created_at.is_finite()
            || row.revision < 1
            || !keys.insert(row.rowid)
            || row
                .live
                .is_some_and(|live| live.owner != owner || live.rowid != row.rowid)
        {
            return Err(IncoherentQueueFacts);
        }
    }
    let mut ordered: Vec<_> = rows.iter().collect();
    ordered.sort_by(|a, b| {
        // Finite SQLite REAL values, then the integer rowid tie-break.
        a.created_at
            .partial_cmp(&b.created_at)
            .expect("finite timestamps")
            .then_with(|| a.rowid.cmp(&b.rowid))
    });
    let count = requested_limit.clamp(1, MAX_CHUNK_ROWS) as usize;
    let pending = ordered
        .into_iter()
        .take(count)
        .map(|row| {
            let upsert = row.operation == "upsert"
                && row
                    .live
                    .is_some_and(|live| live.rowid != 0 && !live.deleted && live.nonempty_body);
            PendingHint {
                rowid: row.rowid,
                revision: row.revision,
                eligibility: if upsert {
                    Eligibility::Upsert
                } else {
                    Eligibility::ReconcileNonUpsert
                },
            }
        })
        .collect();
    Ok(QueueBatch {
        owner,
        fingerprint,
        pending,
    })
}

/// Exact, fresh per-key revision observation made after the separate actual
/// indexing attempt. None means a trusted read found no hint for that key.
#[derive(Clone, Copy, Debug)]
pub(crate) struct CurrentHintRevision<'a> {
    pub(crate) owner: &'a str,
    pub(crate) fingerprint: &'a str,
    pub(crate) rowid: i64,
    pub(crate) revision: Option<i64>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum HintDisposition {
    // Legacy counts an applied upsert when its hint disappeared.
    AppliedUpsert,
    // Candidate for the exact revision-bound created_at=0 update only.
    DeferUnchangedUpsert,
    // A changed/missing non-upsert or changed upsert is left alone.
    LeaveChangedOrGone,
    // Candidate for the separate vector/custody-dependent deletion path.
    // This is NOT a delete instruction or a confirmed effect.
    UnchangedNonUpsertCandidate,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct HintDecision {
    pub(crate) rowid: i64,
    pub(crate) expected_revision: i64,
    pub(crate) disposition: HintDisposition,
}
#[derive(Debug, Eq, PartialEq)]
pub(crate) struct QueueReconciliationPlan {
    pub(crate) decisions: Vec<HintDecision>,
    pub(crate) applied_upserts: usize,
    pub(crate) deferred_upserts: usize,
}

/// Preserve the loop in legacy drain_queue. One explicit current-revision
/// observation is required for every planned key; absence from an incomplete
/// read is not a trusted negative fact. Non-upsert candidates still require
/// actual vector acknowledgement (if chunks exist) and a revision-bound
/// transaction. This function never performs or confirms those effects.
pub(crate) fn plan_queue_reconciliation(
    batch: &QueueBatch<'_>,
    current: &[CurrentHintRevision<'_>],
) -> Result<QueueReconciliationPlan, IncoherentQueueFacts> {
    let known: HashSet<_> = batch.pending.iter().map(|hint| hint.rowid).collect();
    let mut by_row = HashMap::new();
    for observed in current {
        if observed.owner != batch.owner
            || observed.fingerprint != batch.fingerprint
            || observed.revision.is_some_and(|r| r < 1)
            || !known.contains(&observed.rowid)
            || by_row.insert(observed.rowid, observed.revision).is_some()
        {
            return Err(IncoherentQueueFacts);
        }
    }
    if by_row.len() != batch.pending.len() {
        return Err(IncoherentQueueFacts);
    }
    let mut applied = 0;
    let mut upserts = 0;
    let mut decisions = Vec::with_capacity(batch.pending.len());
    for hint in &batch.pending {
        let observed = by_row[&hint.rowid];
        let disposition = match hint.eligibility {
            Eligibility::Upsert => {
                upserts += 1;
                match observed {
                    None => {
                        applied += 1;
                        HintDisposition::AppliedUpsert
                    }
                    Some(r) if r == hint.revision => HintDisposition::DeferUnchangedUpsert,
                    _ => HintDisposition::LeaveChangedOrGone,
                }
            }
            Eligibility::ReconcileNonUpsert if observed == Some(hint.revision) => {
                HintDisposition::UnchangedNonUpsertCandidate
            }
            Eligibility::ReconcileNonUpsert => HintDisposition::LeaveChangedOrGone,
        };
        decisions.push(HintDecision {
            rowid: hint.rowid,
            expected_revision: hint.revision,
            disposition,
        });
    }
    Ok(QueueReconciliationPlan {
        decisions,
        applied_upserts: applied,
        deferred_upserts: upserts - applied,
    })
}

#[cfg(test)]
#[path = "semantic_queue_reconcile_plan_tests.rs"]
mod tests;
