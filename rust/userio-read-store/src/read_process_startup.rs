//! Selection of the existing non-secret startup paths and public model labels.
//! The legacy systemd unit or container supervisor supplies this environment.
//! No request can supply the process selection through this interface.
//! This is **not** evidence of deployment identity, trusted path ancestry,
//! owner selection, credential verification, route origin, or readiness.
//! This selects configuration only; no file access, DB open, listener or grant.
//! In particular do not inspect the whole environment or private launch file.

use crate::{
    context_model_labels::TrustedPublicModelLabelSnapshot,
    read_startup_config::{ReadDependencyState, ReadStartupConfig, ReadStartupError},
};
use std::ffi::OsString;
use userio_core::read_startup_paths::select_read_startup_paths;

#[cfg(test)]
const DATABASE: &str = "USERIO_DB_PATH";
#[cfg(test)]
const RELEASE: &str = "USERIO_RELEASE_FILE";
// Exact public display label selectors used by legacy _context_preferences.
const TEXT_MODEL: &str = "USERIO_AI_MODEL";
const IMAGE_MODEL: &str = "USERIO_AI_IMAGE_MODEL";

/// This only records the configured path selection performed by the current
/// process. The private read-only opener retains the existing path/connection
/// checks. Actual verified authority is separate from selecting or opening the store.
pub struct ProcessSelectedReadStartup {
    config: ReadStartupConfig,
}

impl ProcessSelectedReadStartup {
    /// The process environment is selected by the deployment, exactly as in
    /// legacy runtime.build_service. This opens only the selected SQLite store,
    /// with the existing read-only custody checks, never admitting an owner.
    #[cfg(unix)]
    pub fn open_read_runtime(
        self,
    ) -> Result<trusted_composition::NativeReadRuntimeHandle, &'static str> {
        trusted_composition::compose_process_read_runtime(&self)
            .map_err(|_| "read_store_unavailable")
    }

    pub(crate) fn config(&self) -> &ReadStartupConfig {
        &self.config
    }

    pub(crate) fn dependency_state(&self) -> ReadDependencyState {
        ReadDependencyState::Unverified
    }
}

/// Actual process source adapter. Select only the
/// exact existing non-secret names; never enumerate environment entries.
pub fn read_current_process_startup(
) -> Result<ProcessSelectedReadStartup, userio_core::read_startup_paths::ReadStartupPathError> {
    select_startup(|name| std::env::var_os(name))
}

/// Private seam also allows a synthetic fixture without mutating or reading
/// the real deployment environment during tests.
fn select_startup(
    mut select: impl FnMut(&str) -> Option<OsString>,
) -> Result<ProcessSelectedReadStartup, ReadStartupError> {
    let paths = select_read_startup_paths(&mut select)?;
    Ok(with_selected_model_labels(select, |labels| ProcessSelectedReadStartup {
        config: ReadStartupConfig::from_selected_paths(paths, labels),
    }))
}

// The deployment supplies these two existing public labels. This same
// selection is used by both the ordinary read startup and the protected
// restored stage reader without selecting or reopening a database path.
fn with_selected_model_labels<R>(
    mut select:impl FnMut(&str)->Option<OsString>,
    build:impl FnOnce(TrustedPublicModelLabelSnapshot<'_>)->R,
)->R {
    let text = select(TEXT_MODEL).map(OsString::into_string).transpose();
    let image = select(IMAGE_MODEL).map(OsString::into_string).transpose();
    let labels = match (&text, &image) {
        (Ok(text), Ok(image)) => TrustedPublicModelLabelSnapshot::Known {
            text: text.as_deref(),
            image: image.as_deref(),
        },
        _ => TrustedPublicModelLabelSnapshot::Unavailable,
    };
    build(labels)
}
pub(crate) fn current_public_context_model_labels()->Result<
    crate::context_model_labels::PublicContextModelLabels,
    crate::context_model_labels::ModelLabelSnapshotUnavailable,
> {
    with_selected_model_labels(|name|std::env::var_os(name),crate::context_model_labels::PublicContextModelLabels::from_startup_snapshot)
}

// Private combined selection retains existing configuration, not readiness.
#[allow(dead_code)]
#[path = "read_combined_startup_selection.rs"]
mod combined_selection;

#[cfg(all(unix, feature = "raw-http-transport"))]
#[path = "native_raw_configured_transport.rs"]
pub(super) mod raw_configured_transport;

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
                    TEXT_MODEL | IMAGE_MODEL => None,
                    _ => panic!("unexpected environment name"),
                }
            });
            if let Some(error) = case["expected_error"].as_str() {
                assert_eq!(result.err().unwrap().message(), error);
                assert_eq!(selected, [DATABASE]);
            } else {
                let observed = result.unwrap();
                assert_eq!(selected, [DATABASE, RELEASE, TEXT_MODEL, IMAGE_MODEL]);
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
                let labels = observed.config().context_model_labels().unwrap();
                assert_eq!(labels.text(), "MiniMax-M2.7");
                assert_eq!(labels.image(), "MiniMax-M3.1-Flash");
            }
        }
    }

    #[test]
    fn real_startup_selection_matches_existing_known_label_fixture() {
        let cases: Value =
            serde_json::from_str(include_str!("../tests/fixtures/context_model_labels.json"))
                .unwrap();
        for case in cases
            .as_array()
            .unwrap()
            .iter()
            .filter(|case| case["snapshot"] == true)
        {
            let mut selected = Vec::new();
            let observed = select_startup(|name| {
                selected.push(name.to_owned());
                match name {
                    DATABASE => Some(OsString::from("/fictional/database.sqlite")),
                    RELEASE => None,
                    TEXT_MODEL => case["text"].as_str().map(OsString::from),
                    IMAGE_MODEL => case["image"].as_str().map(OsString::from),
                    _ => panic!("unexpected environment name"),
                }
            })
            .unwrap();
            assert_eq!(selected, [DATABASE, RELEASE, TEXT_MODEL, IMAGE_MODEL]);
            let labels = observed.config().context_model_labels().unwrap();
            assert_eq!(
                serde_json::json!({"text":labels.text(),"image":labels.image()}),
                case["expected"],
                "{}",
                case["name"]
            );
            assert_eq!(observed.dependency_state(), ReadDependencyState::Unverified);
        }
    }

    #[cfg(unix)]
    #[test]
    fn invalid_model_label_encoding_keeps_the_snapshot_unavailable() {
        use std::os::unix::ffi::OsStringExt;
        for invalid_name in [TEXT_MODEL, IMAGE_MODEL] {
            let observed = select_startup(|name| match name {
                DATABASE => Some(OsString::from("/fictional/database.sqlite")),
                RELEASE => None,
                TEXT_MODEL | IMAGE_MODEL if name == invalid_name => {
                    Some(OsString::from_vec(vec![0xff]))
                }
                TEXT_MODEL | IMAGE_MODEL => Some(OsString::from("fictional-model")),
                _ => panic!("unexpected name"),
            })
            .unwrap();
            assert_eq!(
                observed.config().database_path(),
                Path::new("/fictional/database.sqlite")
            );
            assert!(observed.config().context_model_labels().is_err());
            assert_eq!(observed.dependency_state(), ReadDependencyState::Unverified);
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
            TEXT_MODEL | IMAGE_MODEL => None,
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
