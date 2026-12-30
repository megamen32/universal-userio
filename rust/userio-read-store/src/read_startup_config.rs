//! Read-only startup configuration slice from existing Python runtime.main.
//! No process environment read, database open/create/migrate, release file
//! access, warmup, credential handling, listener, or owner admission.
//! Callers must supply the explicitly selected deployment-owned path values.
//! Public context labels are optional trusted startup metadata, not defaults
//! when the entire snapshot is unavailable.

use crate::context_model_labels::{
    ModelLabelSnapshotUnavailable, PublicContextModelLabels, TrustedPublicModelLabelSnapshot,
};
use std::path::{Path, PathBuf};

const MAX_PATH_BYTES: usize = 4096;
const DEFAULT_RELEASE_FILE: &str = "/opt/universal-userio/.userio-release.json";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ReadStartupError {
    DatabasePathRequired,
    InvalidDatabasePath,
}

impl ReadStartupError {
    pub(crate) fn message(self) -> &'static str {
        match self {
            Self::DatabasePathRequired => "USERIO_DB_PATH is required",
            Self::InvalidDatabasePath => "invalid USERIO_DB_PATH",
        }
    }
}

/// Parsing paths cannot certify dependencies, policy, identity, authorization
/// or service readiness. Existing private bootstrap /readyz stays unavailable
/// until the actual trusted runtime verifies all mandatory dependencies.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ReadDependencyState {
    Unverified,
}

pub(crate) struct ReadStartupConfig {
    database: PathBuf,
    release_file: Option<PathBuf>,
    context_model_labels: Result<PublicContextModelLabels, ModelLabelSnapshotUnavailable>,
}

fn bounded_path(value: &str) -> bool {
    value.len() <= MAX_PATH_BYTES && !value.contains('\0')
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
        let database = supplied_database.unwrap_or("");
        if !bounded_path(database) {
            return Err(ReadStartupError::InvalidDatabasePath);
        }
        let database = database
            .trim_matches(|c: char| c.is_whitespace() || ('\u{1c}'..='\u{1f}').contains(&c));
        if database.is_empty() {
            return Err(ReadStartupError::DatabasePathRequired);
        }
        let release = supplied_release_file.unwrap_or(DEFAULT_RELEASE_FILE);
        // Optional metadata failure must not invalidate an ordinary DB config.
        // Overlong/NUL paths are defensive non-parity refusals; never substitute
        // the default for an invalid explicit selection.
        let release_file =
            (!release.is_empty() && bounded_path(release)).then(|| PathBuf::from(release));
        Ok(Self {
            database: PathBuf::from(database),
            release_file,
            context_model_labels: PublicContextModelLabels::from_startup_snapshot(public_model_labels),
        })
    }

    pub(crate) fn database_path(&self) -> &Path {
        &self.database
    }

    pub(crate) fn release_file(&self) -> Option<&Path> {
        self.release_file.as_deref()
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
        assert_eq!(config.context_model_labels(), Err(ModelLabelSnapshotUnavailable));
        assert_eq!(config.dependency_state(), ReadDependencyState::Unverified);
        let explicit = ReadStartupConfig::parse_with_model_labels(
            Some("fixture-db"),
            None,
            TrustedPublicModelLabelSnapshot::Known { text: None, image: None },
        ).unwrap();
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
