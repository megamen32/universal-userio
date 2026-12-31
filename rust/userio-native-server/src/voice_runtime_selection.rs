//! Exact optional worker selection from the existing Python runtime config.
//! This is an eligibility observation, not readiness, admission, a worker
//! launch, or permission to contact an account/host. The eventual native
//! runtime supervisor must still obtain its already trusted configuration
//! and admitted worker effects; no configuration source is accessed here.

const APPROVED_TELEMOST_SSH_HOSTS: &[&str] = &["192.168.2.5", "192.168.2.75"];

/// The four existing selection values only. In particular no question-phone
/// account, target, actor or store-generation is needed to select its worker.
pub(crate) struct ExplicitSelection<'a> {
    pub matrix_inbound_accounts: Option<&'a str>,
    pub question_phone_enabled: Option<&'a str>,
    pub telemost_local: Option<&'a str>,
    pub telemost_ssh_host: Option<&'a str>,
}

#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub(crate) enum RecorderMode {
    Local,
    Ssh,
}

#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub(crate) struct VoiceRuntimePlan {
    pub matrix_inbound: bool,
    pub question_phone: bool,
    pub telemost_recorder: bool,
}

fn python_strip(value: &str) -> &str {
    value.trim_matches(|c: char| c.is_whitespace() || matches!(c, '\u{1c}'..='\u{1f}'))
}

/// Same exact shared recorder decision used by both the legacy runtime voice
/// plan and meeting command selection. This returns only a mode, not a host,
/// command, credentials, or authorization. LOCAL is exact and takes priority.
pub(crate) fn recorder_mode(local: Option<&str>, ssh_host: Option<&str>) -> Option<RecorderMode> {
    if local == Some("1") {
        Some(RecorderMode::Local)
    } else if ssh_host.is_some_and(|host| APPROVED_TELEMOST_SSH_HOSTS.contains(&host)) {
        Some(RecorderMode::Ssh)
    } else {
        None
    }
}

/// Production pure selection for the future native worker supervisor.
/// Neither disabled nor selected voice workers change core read readiness.
pub(crate) fn voice_runtime_plan(input: &ExplicitSelection<'_>) -> VoiceRuntimePlan {
    let matrix_inbound = input
        .matrix_inbound_accounts
        .unwrap_or("")
        .split(',')
        .any(|value| !python_strip(value).is_empty());
    // Legacy voice_runtime_plan uses enabled || config_ready(config_from_env).
    // config_ready itself implies the same trimmed ENABLED=="1". Therefore
    // incomplete pinned route configuration still selects the optional worker,
    // just as legacy does; downstream config_ready must still refuse it.
    let question_phone = python_strip(input.question_phone_enabled.unwrap_or("")) == "1";
    VoiceRuntimePlan {
        matrix_inbound,
        question_phone,
        telemost_recorder: recorder_mode(input.telemost_local, input.telemost_ssh_host).is_some(),
    }
}

#[path = "voice_incoming_socket_plan.rs"]
pub(crate) mod incoming_socket_plan;

#[cfg(test)]
#[path = "voice_runtime_selection_tests.rs"]
mod tests;
