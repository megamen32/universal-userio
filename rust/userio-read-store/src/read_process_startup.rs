//! Private selection of the two existing non-secret process startup paths.
//! The legacy systemd unit or container supervisor supplies this environment.
//! No request can supply the process selection through this interface.
//! This is **not** evidence of deployment identity, trusted path ancestry,
//! owner selection, credential verification, route origin, or readiness.
//! There is no production caller, file access, DB open, listener or grant.
//! In particular do not inspect the whole environment or private launch file.

use crate::read_startup_config::{ReadDependencyState, ReadStartupConfig, ReadStartupError};
use std::ffi::OsString;

const DATABASE: &str = "USERIO_DB_PATH";
const RELEASE: &str = "USERIO_RELEASE_FILE";

/// This only records the configured path selection performed by the current
/// process. A separate trusted startup adapter must establish path/connection
/// provenance and actual verified authority before composing any read service.
pub(crate) struct ProcessSelectedReadStartup {
    config: ReadStartupConfig,
}

impl ProcessSelectedReadStartup {
    pub(crate) fn config(&self) -> &ReadStartupConfig {
        &self.config
    }

    pub(crate) fn dependency_state(&self) -> ReadDependencyState {
        ReadDependencyState::Unverified
    }
}

/// Actual source adapter, deliberately uncalled at runtime. Select only the
/// exact existing non-secret names; never enumerate environment entries.
pub(crate) fn read_current_process_startup() -> Result<ProcessSelectedReadStartup, ReadStartupError>
{
    select_startup(|name| std::env::var_os(name))
}

/// Private seam also allows a synthetic fixture without mutating or reading
/// the real deployment environment during tests.
fn select_startup(
    mut select: impl FnMut(&str) -> Option<OsString>,
) -> Result<ProcessSelectedReadStartup, ReadStartupError> {
    let database = select(DATABASE)
        .map(|value| {
            value
                .into_string()
                .map_err(|_| ReadStartupError::InvalidDatabasePath)
        })
        .transpose()?;
    // The existing _required database check precedes the optional release
    // selection. Validate the path before looking up that second key.
    let first = ReadStartupConfig::parse(database.as_deref(), None)?;
    let release = select(RELEASE);
    let config = match release {
        None => first,
        Some(value) => {
            // Non-UTF-8 explicit optional metadata is unavailable, not
            // silently replaced by the absent-only default release path.
            let release = value.into_string().unwrap_or_default();
            ReadStartupConfig::parse(database.as_deref(), Some(&release))?
        }
    };
    Ok(ProcessSelectedReadStartup { config })
}

// Private Unix composition only. No constructor for real deployment trust
// exists in repository source; non-Unix path identity remains unavailable.
#[cfg(unix)]
#[allow(dead_code)]
#[path = "read_trusted_startup_composition.rs"]
pub(super) mod trusted_composition;

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;
    use std::path::Path;

    #[test]
    fn exact_existing_nonsecret_path_selection_and_missing_database() {
        let cases: Value =
            serde_json::from_str(include_str!("../tests/fixtures/read_startup_config.json"))
                .unwrap();
        for case in cases.as_array().unwrap() {
            let mut selected = Vec::new();
            let result = select_startup(|name| {
                selected.push(name.to_owned());
                match name {
                    DATABASE => case["database"].as_str().map(OsString::from),
                    RELEASE => case["release"].as_str().map(OsString::from),
                    _ => panic!("unexpected environment name"),
                }
            });
            if let Some(error) = case["expected_error"].as_str() {
                assert_eq!(result.err().unwrap().message(), error);
                assert_eq!(selected, [DATABASE]);
            } else {
                let observed = result.unwrap();
                assert_eq!(selected, [DATABASE, RELEASE]);
                assert_eq!(
                    observed.config().database_path(),
                    Path::new(case["expected_database"].as_str().unwrap())
                );
                assert_eq!(
                    observed.config().release_file(),
                    case["expected_release"].as_str().map(Path::new)
                );
                assert_eq!(observed.dependency_state(), ReadDependencyState::Unverified);
                assert_eq!(
                    observed.config().dependency_state(),
                    ReadDependencyState::Unverified
                );
                assert!(observed.config().context_model_labels().is_err());
            }
        }
    }

    #[cfg(unix)]
    #[test]
    fn invalid_encoding_is_not_a_default_path_or_trust() {
        use std::os::unix::ffi::OsStringExt;
        let mut selected = Vec::new();
        let invalid = select_startup(|name| {
            selected.push(name.to_owned());
            Some(OsString::from_vec(vec![0xff]))
        });
        assert!(matches!(
            invalid,
            Err(ReadStartupError::InvalidDatabasePath)
        ));
        assert_eq!(selected, [DATABASE]);

        let observed = select_startup(|name| match name {
            DATABASE => Some(OsString::from("/fictional/database.sqlite")),
            RELEASE => Some(OsString::from_vec(vec![0xff])),
            _ => panic!("unexpected name"),
        })
        .unwrap();
        assert_eq!(
            observed.config().database_path(),
            Path::new("/fictional/database.sqlite")
        );
        assert!(observed.config().release_file().is_none());
        assert_eq!(observed.dependency_state(), ReadDependencyState::Unverified);
    }
}
