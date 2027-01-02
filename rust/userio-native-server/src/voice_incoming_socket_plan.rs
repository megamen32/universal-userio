//! Exact legacy optional voice host incoming socket setup selection only.
//! The fixed incoming sibling and group/mode are nonsecret configuration
//! facts, not authenticated peer identity, a bound socket, or owner access.
//! No filesystem read, group lookup, chmod/chown, unlink, listen or phone
//! effect. Default probe and existing runtime selection never call this.
use std::{
    ffi::OsString,
    path::{Path, PathBuf},
};
const SOURCE: &str = "AGENTCALL_INCOMING_SOCKET_GID";

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum GroupSelection {
    Configured(u32),
    // Legacy grp.getgrnam("asterisk").gr_gid remains a separate effect.
    UnresolvedAsterisk,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct MissingAuthenticatedPeer;
#[derive(Debug, Eq, PartialEq)]
pub(crate) struct IncomingSocketPlan {
    path: PathBuf,
    mode: u32,
    group: GroupSelection,
    peer: MissingAuthenticatedPeer,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum PlanError {
    InvalidGroup,
    InvalidControlPath,
}

fn select_plan(
    control_path: &Path,
    mut source: impl FnMut(&'static str) -> Option<OsString>,
) -> Result<IncomingSocketPlan, PlanError> {
    let group = match source(SOURCE) {
        None => GroupSelection::UnresolvedAsterisk,
        Some(raw) => {
            let raw = raw.into_string().map_err(|_| PlanError::InvalidGroup)?;
            // BackendConfig.from_environment exact re.fullmatch
            // [1-9][0-9]{0,9}, with signed 32-bit upper bound.
            if raw.is_empty()
                || raw.len() > 10
                || !matches!(raw.as_bytes().first(), Some(b'1'..=b'9'))
                || !raw.bytes().all(|b| b.is_ascii_digit())
            {
                return Err(PlanError::InvalidGroup);
            }
            let gid = raw
                .parse::<u32>()
                .ok()
                .filter(|v| *v <= i32::MAX as u32)
                .ok_or(PlanError::InvalidGroup)?;
            GroupSelection::Configured(gid)
        }
    };
    if control_path.file_name().is_none() {
        return Err(PlanError::InvalidControlPath);
    }
    // Path.with_name("incoming.sock") from legacy run(). Do not create the
    // sibling or infer a trusted path from the projected control path.
    let path = control_path.with_file_name("incoming.sock");
    if path == control_path {
        return Err(PlanError::InvalidControlPath);
    }
    Ok(IncomingSocketPlan {
        path,
        mode: 0o660,
        group,
        peer: MissingAuthenticatedPeer,
    })
}

/// Same fixed environment source as the separate legacy voice process.
/// The caller has no arbitrary environment name or group/path effect API.
pub(crate) fn select_current_voice_incoming_setup(
    projected_control_path: &Path,
) -> Result<IncomingSocketPlan, PlanError> {
    select_plan(projected_control_path, |name| std::env::var_os(name))
}

#[cfg(test)]
#[path = "voice_incoming_socket_plan_tests.rs"]
mod tests;
