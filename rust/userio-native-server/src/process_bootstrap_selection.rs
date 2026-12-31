//! Exact selected nonsecret process startup facts for the existing runtime
//! constructor and later shutdown. No worker/provider/account start, database
//! open, credential or readiness/admission. Default probe bootstrap does not
//! select these optional full-runtime facts.
use crate::voice_runtime_selection::{
    recorder_mode, voice_runtime_plan, ExplicitSelection, RecorderMode, VoiceRuntimePlan,
};
use crate::summary_maintenance_schedule::{SummaryMaintenanceSchedule, SummaryScheduleError};
use std::{ffi::OsString, time::Duration};

#[derive(Debug, Eq, PartialEq)]
pub(crate) enum ProcessBootstrapError {
    InvalidText(&'static str),
    InvalidTiming(&'static str),
}

/// Immutable retained configuration facts only. Never retain the raw account
/// list, SSH host text, or other environment values. Worker plan is selection,
/// not account/provider eligibility, configuration readiness or launch.
pub(crate) struct SelectedProcessNonsecretStartup {
    summary_interval: Duration,
    telegram_reconcile_interval: Duration,
    voice: VoiceRuntimePlan,
    recorder: Option<RecorderMode>,
}

impl SelectedProcessNonsecretStartup {
    pub(crate) fn summary_interval(&self) -> Duration {
        self.summary_interval
    }

    /// The future exclusive retention role retains this single schedule.
    /// No worker/store effect or authorization is created by construction.
    pub(crate) fn summary_schedule(
        &self,
        started_at: Duration,
    ) -> Result<SummaryMaintenanceSchedule, SummaryScheduleError> {
        SummaryMaintenanceSchedule::new(self.summary_interval, started_at)
    }
    pub(crate) fn telegram_reconcile_interval(&self) -> Duration {
        self.telegram_reconcile_interval
    }
    pub(crate) fn voice_plan(&self) -> VoiceRuntimePlan {
        self.voice
    }
    pub(crate) fn recorder_mode(&self) -> Option<RecorderMode> {
        self.recorder
    }
}

fn selected_text(
    source: &mut impl FnMut(&'static str) -> Option<OsString>,
    name: &'static str,
) -> Result<Option<String>, ProcessBootstrapError> {
    source(name)
        .map(|value| {
            value
                .into_string()
                .map_err(|_| ProcessBootstrapError::InvalidText(name))
        })
        .transpose()
}

fn finite_timing(
    value: Option<&str>,
    default: f64,
    name: &'static str,
) -> Result<f64, ProcessBootstrapError> {
    // Legacy float(environment.get(name, default) or default): absence and
    // exact empty are defaults, whitespace-only is not. Preserve common
    // Python ASCII decimal/scientific lexemes including digit separators.
    // Unsupported Unicode numeric lexemes/nonfinite/overflow are unproved,
    // never silently defaulted or converted into a longer wait.
    let Some(value) = value.filter(|value| !value.is_empty()) else {
        return Ok(default);
    };
    let text = value.trim();
    if !text.is_ascii() || text.is_empty() {
        return Err(ProcessBootstrapError::InvalidTiming(name));
    }
    let bytes = text.as_bytes();
    if bytes.iter().enumerate().any(|(i, b)| {
        *b == b'_'
            && (i == 0
                || i + 1 == bytes.len()
                || !bytes[i - 1].is_ascii_digit()
                || !bytes[i + 1].is_ascii_digit())
    }) {
        return Err(ProcessBootstrapError::InvalidTiming(name));
    }
    let normalized = text.replace('_', "");
    let parsed = normalized
        .parse::<f64>()
        .map_err(|_| ProcessBootstrapError::InvalidTiming(name))?;
    if !parsed.is_finite() {
        return Err(ProcessBootstrapError::InvalidTiming(name));
    }
    Ok(parsed)
}

fn duration(value: f64, name: &'static str) -> Result<Duration, ProcessBootstrapError> {
    Duration::try_from_secs_f64(value).map_err(|_| ProcessBootstrapError::InvalidTiming(name))
}

fn select_nonsecret_startup(
    mut source: impl FnMut(&'static str) -> Option<OsString>,
) -> Result<SelectedProcessNonsecretStartup, ProcessBootstrapError> {
    // Exact relative legacy selection order for the represented facts:
    // SummaryCacheMaintenance ctor, voice_runtime_plan, Telegram delivery
    // reconciliation worker ctor. All actual worker/provider effects absent.
    const SUMMARY: &str = "USERIO_SUMMARY_MAINTENANCE_SECONDS";
    let summary = selected_text(&mut source, SUMMARY)?;
    let summary_interval = duration(
        finite_timing(summary.as_deref(), 3600.0, SUMMARY)?.clamp(60.0, 86_400.0),
        SUMMARY,
    )?;

    let matrix = selected_text(&mut source, "USERIO_MATRIX_INBOUND_ACCOUNTS")?;
    let question = selected_text(&mut source, "USERIO_QUESTION_PHONE_ENABLED")?;
    let local = selected_text(&mut source, "USERIO_TELEMOST_LOCAL")?;
    let ssh = selected_text(&mut source, "USERIO_TELEMOST_SSH_HOST")?;
    let voice = voice_runtime_plan(&ExplicitSelection {
        matrix_inbound_accounts: matrix.as_deref(),
        question_phone_enabled: question.as_deref(),
        telemost_local: local.as_deref(),
        telemost_ssh_host: ssh.as_deref(),
    });
    let recorder = recorder_mode(local.as_deref(), ssh.as_deref());

    const RECONCILE: &str = "USERIO_TELEGRAM_DELIVERY_RECONCILE_POLL_SECONDS";
    let reconcile = selected_text(&mut source, RECONCILE)?;
    let telegram_reconcile_interval = duration(
        finite_timing(reconcile.as_deref(), 5.0, RECONCILE)?.clamp(1.0, 60.0),
        RECONCILE,
    )?;
    Ok(SelectedProcessNonsecretStartup {
        summary_interval,
        telegram_reconcile_interval,
        voice,
        recorder,
    })
}

/// Actual process selection for future full-runtime constructor only. Fixed
/// source names, no environment enumeration, secrets or worker starts.
pub(crate) fn select_current_process_nonsecret_startup(
) -> Result<SelectedProcessNonsecretStartup, ProcessBootstrapError> {
    select_nonsecret_startup(|name| std::env::var_os(name))
}

fn select_shutdown_drain(
    mut source: impl FnMut(&'static str) -> Option<OsString>,
) -> Result<Duration, ProcessBootstrapError> {
    const DRAIN: &str = "USERIO_SHUTDOWN_DRAIN_SECONDS";
    let value = selected_text(&mut source, DRAIN)?;
    // Legacy InFlight.drain clamps only to nonnegative seconds. Reject
    // unrepresentable finite durations rather than invent a timeout.
    duration(finite_timing(value.as_deref(), 3.0, DRAIN)?.max(0.0), DRAIN)
}

/// The legacy process reads this setting in its finally/drain phase, not
/// startup. Keep that timing separate. No drain or stop effect here.
pub(crate) fn select_current_process_shutdown_drain() -> Result<Duration, ProcessBootstrapError> {
    select_shutdown_drain(|name| std::env::var_os(name))
}

#[cfg(test)]
#[path = "process_bootstrap_selection_tests.rs"]
mod tests;
