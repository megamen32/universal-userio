//! Read-only startup configuration slice from existing Python runtime.main.
//! No process environment read, database open/create/migrate, release file
//! access, warmup, credential handling, listener, or owner admission.
//! Callers must supply the explicitly selected deployment-owned path values.
//! Public context labels are optional trusted startup metadata, not defaults
//! when the entire snapshot is unavailable.

use crate::context_model_labels::{
    ModelLabelSnapshotUnavailable, PublicContextModelLabels, TrustedPublicModelLabelSnapshot,
};
use std::path::Path;
pub(crate) use userio_core::read_startup_paths::ReadStartupPathError as ReadStartupError;
use userio_core::read_startup_paths::ReadStartupPaths;
#[cfg(test)]
use userio_core::read_startup_paths::MAX_READ_STARTUP_PATH_BYTES as MAX_PATH_BYTES;

/// Parsing paths cannot certify dependencies, policy, identity, authorization
/// or service readiness. Existing private bootstrap /readyz stays unavailable
/// until the actual trusted runtime verifies all mandatory dependencies.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ReadDependencyState {
    Unverified,
}

pub(crate) struct ReadStartupConfig {
    paths: ReadStartupPaths,
    context_model_labels: Result<PublicContextModelLabels, ModelLabelSnapshotUnavailable>,
}

impl ReadStartupConfig {
    /// The Python DB value uses _required().strip(), including the Python
    /// whitespace control separators. Release path selection is absent-only
    /// defaulting, with no whitespace trim. Empty release would refer to the
    /// working directory (not a regular identity file); map it to unavailable
    /// rather than perform a filesystem access.
    pub(crate) fn parse(
        supplied_database: Option<&str>,
        supplied_release_file: Option<&str>,
    ) -> Result<Self, ReadStartupError> {
        Self::parse_with_model_labels(
            supplied_database,
            supplied_release_file,
            TrustedPublicModelLabelSnapshot::Unavailable,
        )
    }

    pub(crate) fn parse_with_model_labels(
        supplied_database: Option<&str>,
        supplied_release_file: Option<&str>,
        public_model_labels: TrustedPublicModelLabelSnapshot<'_>,
    ) -> Result<Self, ReadStartupError> {
        let paths = ReadStartupPaths::parse(supplied_database, supplied_release_file)?;
        Ok(Self::from_selected_paths(paths, public_model_labels))
    }

    /// The process-selected path and optional public labels are deliberately
    /// still unverified as a deployment, policy, identity or readiness.
    pub(crate) fn from_selected_paths(
        paths: ReadStartupPaths,
        public_model_labels: TrustedPublicModelLabelSnapshot<'_>,
    ) -> Self {
        Self {
            paths,
            context_model_labels: PublicContextModelLabels::from_startup_snapshot(
                public_model_labels,
            ),
        }
    }

    pub(crate) fn database_path(&self) -> &Path {
        self.paths.database_path()
    }

    pub(crate) fn release_file(&self) -> Option<&Path> {
        self.paths.release_file()
    }

    pub(crate) fn context_model_labels(
        &self,
    ) -> Result<&PublicContextModelLabels, ModelLabelSnapshotUnavailable> {
        self.context_model_labels.as_ref().map_err(|error| *error)
    }

    pub(crate) fn dependency_state(&self) -> ReadDependencyState {
        ReadDependencyState::Unverified
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;

    #[test]
    fn missing_context_snapshot_is_distinct_from_known_unset_at_startup() {
        let config = ReadStartupConfig::parse(Some("fixture-db"), None).unwrap();
        assert_eq!(
            config.context_model_labels(),
            Err(ModelLabelSnapshotUnavailable)
        );
        assert_eq!(config.dependency_state(), ReadDependencyState::Unverified);
        let explicit = ReadStartupConfig::parse_with_model_labels(
            Some("fixture-db"),
            None,
            TrustedPublicModelLabelSnapshot::Known {
                text: None,
                image: None,
            },
        )
        .unwrap();
        let labels = explicit.context_model_labels().unwrap();
        assert_eq!(labels.text(), "MiniMax-M2.7");
        assert_eq!(labels.image(), "MiniMax-M3.1-Flash");
        assert_eq!(explicit.dependency_state(), ReadDependencyState::Unverified);
    }

    #[test]
    fn exact_existing_python_configuration_selection() {
        let cases: Value =
            serde_json::from_str(include_str!("../tests/fixtures/read_startup_config.json"))
                .unwrap();
        for case in cases.as_array().unwrap() {
            let result =
                ReadStartupConfig::parse(case["database"].as_str(), case["release"].as_str());
            if let Some(expected) = case["expected_error"].as_str() {
                assert_eq!(
                    result.err().unwrap().message(),
                    expected,
                    "{}",
                    case["name"]
                );
            } else {
                let config = result.unwrap();
                assert_eq!(
                    config.database_path().to_str(),
                    case["expected_database"].as_str()
                );
                assert_eq!(
                    config.release_file().and_then(Path::to_str),
                    case["expected_release"].as_str()
                );
                assert_eq!(config.dependency_state(), ReadDependencyState::Unverified);
            }
        }
    }

    #[test]
    fn malformed_supplied_values_never_fabricate_ready_or_default() {
        let long = "x".repeat(MAX_PATH_BYTES + 1);
        for bad in [long.as_str(), "fixture\0db"] {
            assert_eq!(
                ReadStartupConfig::parse(Some(bad), None).err(),
                Some(ReadStartupError::InvalidDatabasePath)
            );
            let config = ReadStartupConfig::parse(Some("fixture-db"), Some(bad)).unwrap();
            assert_eq!(config.release_file(), None);
            assert_eq!(config.dependency_state(), ReadDependencyState::Unverified);
        }
    }
}
