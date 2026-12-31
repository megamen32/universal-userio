//! Exact existing MAX per-account poll backoff, no provider effects.
//! The future owned worker supplies its already trusted snapshot pair and
//! actual bound completion/failure observation. This policy neither admits
//! an account, loads credentials, creates a job, nor reads a real clock.
use std::collections::BTreeMap;

const MAX_RETRY_SECONDS: f64 = 60.0;

pub(crate) struct PollSnapshotKey<'a> {
    pub owner: &'a str,
    pub account: &'a str,
    pub provider: &'a str,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum DueObservation {
    Due,
    Deferred,
}

#[derive(Clone, Copy, Debug)]
pub(crate) enum PollObservation {
    Completed,
    FailedAt(f64),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct IncoherentFacts;

#[derive(Default, Debug)]
pub(crate) struct ConnectedPollRetry {
    // The legacy key is EXACTLY (user_id,id), not account id alone.
    retry_after: BTreeMap<String, BTreeMap<String, f64>>,
}

fn valid_key(key: &PollSnapshotKey<'_>) -> Result<(), IncoherentFacts> {
    if key.owner.is_empty() || key.account.is_empty() {
        return Err(IncoherentFacts);
    }
    Ok(())
}

fn valid_time(time: f64) -> Result<f64, IncoherentFacts> {
    if time.is_finite() && time >= 0.0 {
        Ok(time)
    } else {
        Err(IncoherentFacts)
    }
}

impl ConnectedPollRetry {
    /// Legacy only consults the monotonic deadline for exact provider "max".
    /// Due is a scheduling observation, never admission or a dispatch ticket.
    pub(crate) fn due(
        &self,
        key: &PollSnapshotKey<'_>,
        monotonic_now: f64,
    ) -> Result<DueObservation, IncoherentFacts> {
        valid_key(key)?;
        if key.provider != "max" {
            return Ok(DueObservation::Due);
        }
        let now = valid_time(monotonic_now)?;
        let until = self
            .retry_after
            .get(key.owner)
            .and_then(|accounts| accounts.get(key.account))
            .copied()
            .unwrap_or(0.0);
        Ok(if now < until {
            DueObservation::Deferred
        } else {
            DueObservation::Due
        })
    }

    /// The existing worker supplies the actual bound poll outcome after an
    /// eligible call: normal return clears; any caught MAX failure records
    /// its own observation time + 60s. No request or outcome is produced here.
    /// Non-MAX outcomes bypass even if the same pair has a MAX deadline.
    pub(crate) fn observe(
        &mut self,
        key: &PollSnapshotKey<'_>,
        outcome: PollObservation,
    ) -> Result<(), IncoherentFacts> {
        valid_key(key)?;
        if key.provider != "max" {
            return Ok(());
        }
        match outcome {
            PollObservation::Completed => {
                if let Some(accounts) = self.retry_after.get_mut(key.owner) {
                    accounts.remove(key.account);
                    if accounts.is_empty() {
                        self.retry_after.remove(key.owner);
                    }
                }
            }
            PollObservation::FailedAt(now) => {
                let deadline = valid_time(now)? + MAX_RETRY_SECONDS;
                if !deadline.is_finite() {
                    return Err(IncoherentFacts);
                }
                self.retry_after
                    .entry(key.owner.to_owned())
                    .or_default()
                    .insert(key.account.to_owned(), deadline);
            }
        }
        Ok(())
    }
}

#[cfg(test)]
#[path = "connected_poll_retry_tests.rs"]
mod tests;
