//! Actual role-bound ordered scheduling source. The legacy worker attempts
//! all configured aliases, even after an individual failure; a known
//! unavailable native child/sink is not an attempted or delivered message.
//! No process launch, provider access, cursor write, ACK or readiness.
use super::{CustodyError, ProtectedGmailAliasSelection};
use userio_core::gmail_role_aliases::GmailAlias;

#[derive(Clone, Copy, PartialEq)]
enum CycleTiming {
    Stop,
    OnceFailure,
    WaitSeconds(f64),
}
struct Cadence {
    interval: f64,
    maximum_backoff: f64,
    consecutive_failures: u8,
    once: bool,
}
impl Cadence {
    // All values originate in the already selected role. Failure accounting
    // saturates at the legacy exponent cap; no overflow or external effects.
    fn after_cycle(&mut self, failed: bool, stopping: bool) -> CycleTiming {
        if stopping {
            return CycleTiming::Stop;
        }
        if failed {
            if self.once {
                return CycleTiming::OnceFailure;
            }
            self.consecutive_failures = self.consecutive_failures.saturating_add(1).min(6);
            return CycleTiming::WaitSeconds(
                self.maximum_backoff.min(
                    (2.0_f64)
                        .powi(i32::from(self.consecutive_failures))
                        .max(2.0),
                ),
            );
        }
        self.consecutive_failures = 0;
        if self.once {
            CycleTiming::Stop
        } else {
            CycleTiming::WaitSeconds(self.interval)
        }
    }
}

struct MissingExactChildConfiguration;
struct MissingVerifiedIngressReceipt;
pub(super) struct ScheduledGmailPollSlot<'a> {
    alias: &'a GmailAlias,
    ordinal: usize,
    limit: i64,
    snapshot_size: i64,
    child_config: MissingExactChildConfiguration,
    ingress_receipt: MissingVerifiedIngressReceipt,
}
pub(super) struct ProtectedGmailPollSchedule<'a, 'p> {
    protected: &'a ProtectedGmailAliasSelection<'p>,
    cadence: Cadence,
    limit: i64,
    snapshot_size: i64,
}
impl<'p> ProtectedGmailAliasSelection<'p> {
    pub(super) fn prepare_dormant_poll_schedule<'a>(
        &'a self,
        once: bool,
    ) -> Result<ProtectedGmailPollSchedule<'a, 'p>, CustodyError> {
        self.protected.metadata.recheck()?;
        self.list.recheck()?;
        let (interval, limit, snapshot_size, maximum_backoff) = self.role.poll_parameters();
        Ok(ProtectedGmailPollSchedule {
            protected: self,
            cadence: Cadence {
                interval,
                maximum_backoff,
                consecutive_failures: 0,
                once,
            },
            limit,
            snapshot_size,
        })
    }
}
impl ProtectedGmailPollSchedule<'_, '_> {
    // Exact ordered slots are borrowed from the same protected list, never
    // synthesized from a request, sorted by name or admitted by category.
    // These are candidate slots only; no next cursor can be produced.
    pub(super) fn ordered_cycle(&self) -> Result<Vec<ScheduledGmailPollSlot<'_>>, CustodyError> {
        self.protected.protected.metadata.recheck()?;
        let aliases = self.protected.list.selected_order()?;
        let slots = aliases
            .iter()
            .enumerate()
            .map(|(ordinal, alias)| ScheduledGmailPollSlot {
                alias,
                ordinal,
                limit: self.limit,
                snapshot_size: self.snapshot_size,
                child_config: MissingExactChildConfiguration,
                ingress_receipt: MissingVerifiedIngressReceipt,
            })
            .collect();
        self.protected.list.recheck()?;
        self.protected.protected.metadata.recheck()?;
        Ok(slots)
    }
    // A future verified worker completion, not a cursor or receipt, selects
    // cadence. No production completion path exists until child/sink custody.
    fn after_observed_cycle(&mut self, failed: bool, stopping: bool) -> CycleTiming {
        self.cadence.after_cycle(failed, stopping)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_legacy_poll_cadence_resets_and_caps() {
        let mut clock = Cadence {
            interval: 60.,
            maximum_backoff: 60.,
            consecutive_failures: 0,
            once: false,
        };
        for delay in [2., 4., 8., 16., 32., 60., 60., 60.] {
            assert!(clock.after_cycle(true, false) == CycleTiming::WaitSeconds(delay));
        }
        assert!(clock.after_cycle(false, false) == CycleTiming::WaitSeconds(60.));
        assert!(clock.after_cycle(true, false) == CycleTiming::WaitSeconds(2.));
        assert!(clock.after_cycle(false, true) == CycleTiming::Stop);
        clock.once = true;
        assert!(clock.after_cycle(true, false) == CycleTiming::OnceFailure);
        assert!(clock.after_cycle(false, false) == CycleTiming::Stop);
        clock.once = false;
        clock.maximum_backoff = 0.5;
        assert!(clock.after_cycle(true, false) == CycleTiming::WaitSeconds(0.5));
    }
}
