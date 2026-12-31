//! Dormant native SMS worker polling step. The actual configured bound read
//! is used only after its schedule allows a step. Captured pages wait for an
//! independently verified same-owner writer sink receipt, which is absent.
//! No cursor progress, ACK, sink, startup activation or actual sleep here.
use super::{
    BoundConfiguredSmsHistoryClient, ConfiguredSmsHistoryError, ObservedBoundSmsHistoryPage,
};
use std::time::{Duration, Instant};
use userio_core::sms_gateway_timestamp::VerifiedNaiveTimezone;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum PollPhase {
    Ready,
    Waiting(Duration),
    AwaitingSink,
    Stopped,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Gate {
    Read,
    Wait(Duration),
    MissingSink,
    Stopped,
}

struct SmsPollSchedule {
    interval: Duration,
    failures: u32,
    once: bool,
    phase: PollPhase,
}
impl SmsPollSchedule {
    fn new(raw: Option<&str>, once: bool) -> Result<Self, ()> {
        let seconds = raw.unwrap_or("5").trim().parse::<f64>().map_err(|_| ())?;
        if !seconds.is_finite() || seconds <= 0.0 {
            return Err(());
        }
        let interval = Duration::try_from_secs_f64(seconds).map_err(|_| ())?;
        if interval.is_zero() {
            return Err(());
        }
        Ok(Self {
            interval,
            failures: 0,
            once,
            phase: PollPhase::Ready,
        })
    }
    fn gate(&mut self, now: Duration) -> Gate {
        match self.phase {
            PollPhase::Ready => Gate::Read,
            PollPhase::Waiting(deadline) if now < deadline => Gate::Wait(deadline - now),
            PollPhase::Waiting(_) => {
                self.phase = PollPhase::Ready;
                Gate::Read
            }
            PollPhase::AwaitingSink => Gate::MissingSink,
            PollPhase::Stopped => Gate::Stopped,
        }
    }
    fn failed(&mut self, now: Duration) -> Option<Duration> {
        if self.phase != PollPhase::Ready {
            return None;
        }
        if self.once {
            self.phase = PollPhase::Stopped;
            return None;
        }
        self.failures = self.failures.saturating_add(1);
        // Existing legacy sms_ingress failure delay:
        // min(60.0, max(interval, 2 ** min(failures, 6))).
        let delay = Duration::from_secs_f64(
            self.interval
                .as_secs_f64()
                .max(2f64.powi(self.failures.min(6) as i32))
                .min(60.0),
        );
        self.phase = PollPhase::Waiting(now.checked_add(delay).unwrap_or(Duration::MAX));
        Some(delay)
    }
    fn captured_without_sink(&mut self) {
        // Legacy clears failures only after poll_once succeeds, including
        // all sink writes and cursor. No actual success receipt exists.
        self.phase = PollPhase::AwaitingSink;
    }
    fn stop(&mut self) {
        self.phase = PollPhase::Stopped;
    }
}

/// A retained captured page (including the original cursor and private
/// normalized envelopes) never becomes a delivery receipt by being captured.
struct PendingSmsDelivery<'read, 'a, 'owner, 'store> {
    captured: ObservedBoundSmsHistoryPage<'read, 'a, 'owner, 'store>,
    blocker: MissingVerifiedWriterReceipt,
}
struct MissingVerifiedWriterReceipt;

enum SmsWorkerStep<'read, 'a, 'owner, 'store> {
    Waiting(Duration),
    Failed {
        error: ConfiguredSmsHistoryError,
        retry: Option<Duration>,
    },
    Captured(PendingSmsDelivery<'read, 'a, 'owner, 'store>),
    MissingSink,
    Stopped,
}

pub(crate) struct ConfiguredSmsWorker<'a, 'owner, 'store> {
    client: BoundConfiguredSmsHistoryClient<'a, 'owner, 'store>,
    schedule: SmsPollSchedule,
    started: Instant,
}

impl<'a, 'owner, 'store> ConfiguredSmsWorker<'a, 'owner, 'store> {
    /// Actual current process legacy interval source; dormant internal
    /// continuous mode only. No raw request flags or source account selection.
    pub(crate) fn from_bound_client(
        client: BoundConfiguredSmsHistoryClient<'a, 'owner, 'store>,
    ) -> Result<Self, ()> {
        let selected = std::env::var_os("USERIO_SMS_POLL_INTERVAL_SECONDS")
            .map(|value| value.into_string().map_err(|_| ()))
            .transpose()?;
        let schedule = SmsPollSchedule::new(selected.as_deref(), false)?;
        Ok(Self {
            client,
            schedule,
            started: Instant::now(),
        })
    }

    fn step<'read>(
        &'read mut self,
        timezone: Option<&dyn VerifiedNaiveTimezone>,
    ) -> SmsWorkerStep<'read, 'a, 'owner, 'store> {
        match self.schedule.gate(self.started.elapsed()) {
            Gate::Wait(remaining) => return SmsWorkerStep::Waiting(remaining),
            Gate::MissingSink => return SmsWorkerStep::MissingSink,
            Gate::Stopped => return SmsWorkerStep::Stopped,
            Gate::Read => {}
        }
        let captured = self.client.read_current_history(timezone);
        match captured {
            Ok(page) => {
                self.schedule.captured_without_sink();
                SmsWorkerStep::Captured(PendingSmsDelivery {
                    captured: page,
                    blocker: MissingVerifiedWriterReceipt,
                })
            }
            Err(error) => {
                let retry = self.schedule.failed(self.started.elapsed());
                SmsWorkerStep::Failed { error, retry }
            }
        }
    }

    fn stop(&mut self) {
        self.schedule.stop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_legacy_failure_backoff_and_stop_without_new_window() {
        let mut schedule = SmsPollSchedule::new(None, false).unwrap();
        let mut now = Duration::ZERO;
        for seconds in [5, 5, 8, 16, 32, 60, 60] {
            assert_eq!(schedule.gate(now), Gate::Read);
            let delay = schedule.failed(now).unwrap();
            assert_eq!(delay, Duration::from_secs(seconds));
            assert_eq!(
                schedule.gate(now + delay - Duration::from_millis(1)),
                Gate::Wait(Duration::from_millis(1))
            );
            now += delay;
        }
        schedule.stop();
        assert_eq!(schedule.gate(now), Gate::Stopped);
        let mut once = SmsPollSchedule::new(None, true).unwrap();
        assert_eq!(once.failed(Duration::ZERO), None);
        assert_eq!(once.gate(Duration::ZERO), Gate::Stopped);
    }
    #[test]
    fn captured_page_is_not_success_even_if_receipt_missing_forever() {
        let mut schedule = SmsPollSchedule::new(Some("7.5"), false).unwrap();
        let now = Duration::ZERO;
        assert_eq!(schedule.failed(now), Some(Duration::from_secs_f64(7.5)));
        assert_eq!(schedule.gate(Duration::from_secs(8)), Gate::Read);
        schedule.captured_without_sink();
        assert_eq!(schedule.failures, 1);
        assert_eq!(schedule.gate(Duration::from_secs(3600)), Gate::MissingSink);
        assert_eq!(schedule.failed(Duration::from_secs(3600)), None);
        assert_eq!(schedule.gate(Duration::from_secs(7200)), Gate::MissingSink);
        schedule.stop();
        assert_eq!(schedule.gate(now), Gate::Stopped);
    }
}
