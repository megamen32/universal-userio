//! Shared non-secret startup path selection. A selection is not evidence of
//! path custody, runtime identity, a verified principal or service readiness.
//! This module does not open files or a database.
use std::{
    ffi::OsString,
    path::{Path, PathBuf},
};

const DATABASE: &str = "USERIO_DB_PATH";
const RELEASE: &str = "USERIO_RELEASE_FILE";
pub const MAX_READ_STARTUP_PATH_BYTES: usize = 4096;
const DEFAULT_RELEASE_FILE: &str = "/opt/universal-userio/.userio-release.json";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReadStartupPathError {
    DatabasePathRequired,
    InvalidDatabasePath,
}

impl ReadStartupPathError {
    pub fn message(self) -> &'static str {
        match self {
            Self::DatabasePathRequired => "USERIO_DB_PATH is required",
            Self::InvalidDatabasePath => "invalid USERIO_DB_PATH",
        }
    }
}

/// Process-selected paths only. No path verification or owner claim.
pub struct ReadStartupPaths {
    database: PathBuf,
    release_file: Option<PathBuf>,
}

fn bounded_path(value: &str) -> bool {
    value.len() <= MAX_READ_STARTUP_PATH_BYTES && !value.contains('\0')
}

impl ReadStartupPaths {
    /// Preserve the existing Python DB required/strip rule and the optional
    /// release path's absent-only default. Invalid explicit release metadata
    /// is unavailable, rather than silently substituted or opened.
    pub fn parse(
        supplied_database: Option<&str>,
        supplied_release_file: Option<&str>,
    ) -> Result<Self, ReadStartupPathError> {
        let database = supplied_database.unwrap_or("");
        if !bounded_path(database) {
            return Err(ReadStartupPathError::InvalidDatabasePath);
        }
        let database = database
            .trim_matches(|c: char| c.is_whitespace() || ('\u{1c}'..='\u{1f}').contains(&c));
        if database.is_empty() {
            return Err(ReadStartupPathError::DatabasePathRequired);
        }
        let release = supplied_release_file.unwrap_or(DEFAULT_RELEASE_FILE);
        let release_file =
            (!release.is_empty() && bounded_path(release)).then(|| PathBuf::from(release));
        Ok(Self {
            database: PathBuf::from(database),
            release_file,
        })
    }

    pub fn database_path(&self) -> &Path {
        &self.database
    }

    pub fn release_file(&self) -> Option<&Path> {
        self.release_file.as_deref()
    }
}

/// The same fixed two-name selection for both native bootstrap and the
/// existing read-store startup planner. Missing DB is checked before optional
/// metadata. No other environment entry is enumerated or selected.
pub fn select_read_startup_paths(
    mut select: impl FnMut(&str) -> Option<OsString>,
) -> Result<ReadStartupPaths, ReadStartupPathError> {
    let database = select(DATABASE)
        .map(|value| {
            value
                .into_string()
                .map_err(|_| ReadStartupPathError::InvalidDatabasePath)
        })
        .transpose()?;
    let first = ReadStartupPaths::parse(database.as_deref(), None)?;
    match select(RELEASE) {
        None => Ok(first),
        Some(value) => {
            let release = value.into_string().unwrap_or_default();
            ReadStartupPaths::parse(database.as_deref(), Some(&release))
        }
    }
}

pub fn select_current_process_read_paths() -> Result<ReadStartupPaths, ReadStartupPathError> {
    select_read_startup_paths(|name| std::env::var_os(name))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exact_process_names_and_required_database_precede_release() {
        let mut selected = Vec::new();
        let err = select_read_startup_paths(|name| {
            selected.push(name.to_owned());
            None
        });
        assert!(matches!(
            err,
            Err(ReadStartupPathError::DatabasePathRequired)
        ));
        assert_eq!(selected, [DATABASE]);

        let mut selected = Vec::new();
        let plan = select_read_startup_paths(|name| {
            selected.push(name.to_owned());
            match name {
                DATABASE => Some(" \u{1c}fixture.sqlite\t".into()),
                RELEASE => Some("".into()),
                _ => panic!("unexpected startup name"),
            }
        })
        .unwrap();
        assert_eq!(selected, [DATABASE, RELEASE]);
        assert_eq!(plan.database_path(), Path::new("fixture.sqlite"));
        assert_eq!(plan.release_file(), None);
        let absent = ReadStartupPaths::parse(Some("fixture.sqlite"), None).unwrap();
        assert_eq!(absent.release_file(), Some(Path::new(DEFAULT_RELEASE_FILE)));
    }

    #[test]
    fn malformed_database_and_explicit_release_never_open_or_substitute() {
        let long = "x".repeat(MAX_READ_STARTUP_PATH_BYTES + 1);
        for value in ["\0", long.as_str()] {
            assert!(matches!(
                ReadStartupPaths::parse(Some(value), None),
                Err(ReadStartupPathError::InvalidDatabasePath)
            ));
            let plan =
                ReadStartupPaths::parse(Some("definitely-missing.sqlite"), Some(value)).unwrap();
            assert_eq!(plan.release_file(), None);
        }
    }

    #[cfg(unix)]
    #[test]
    fn non_utf8_process_inputs_keep_original_refusal_rules() {
        use std::os::unix::ffi::OsStringExt;
        let mut selected = Vec::new();
        let err = select_read_startup_paths(|name| {
            selected.push(name.to_owned());
            Some(OsString::from_vec(vec![0xff]))
        });
        assert!(matches!(
            err,
            Err(ReadStartupPathError::InvalidDatabasePath)
        ));
        assert_eq!(selected, [DATABASE]);
        let plan = select_read_startup_paths(|name| match name {
            DATABASE => Some("fixture.sqlite".into()),
            RELEASE => Some(OsString::from_vec(vec![0xff])),
            _ => panic!("unexpected startup name"),
        })
        .unwrap();
        assert_eq!(plan.release_file(), None);
    }
}
