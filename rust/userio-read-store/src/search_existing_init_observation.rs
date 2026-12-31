//! Observe the exact legacy existing-structure branch inside exclusive
//! fictional normalization custody. A matching catalogue and marker do not
//! certify corpus contents, actual startup, writer authority or readiness.
//! No marker mutation, corpus query, or connection authority is exposed.

use super::SearchNormalizationCustody;
use crate::search_relational_base_schema::search_catalog_observation::{
    observe_search_catalogue, SearchCatalogueError,
};
use rusqlite::types::ValueRef;

const MARKER_QUERY: &str = r#"
SELECT value FROM main.search_index_state
WHERE key='text_backfill_complete' COLLATE BINARY LIMIT 2
"#;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ObservedLegacyMarker {
    ExactZero,
    ExactOne,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum WriterNeededReason {
    MissingMarker,
    InvalidMarker,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ExistingSearchInitializationBranch {
    LegacyStructureSkip(ObservedLegacyMarker),
    WriterNeeded(WriterNeededReason),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ExistingSearchInitializationBlocker {
    MissingActualCorpusSnapshot,
    MissingActualStartupCustody,
    MissingWriterPhaseProof,
}

/// Existing branch observation only, never a successful search/corpus or
/// writable startup receipt. A writer-needed reason is not authorization.
#[derive(Debug, Eq, PartialEq)]
pub(crate) struct ExistingSearchInitializationObservation {
    pub(crate) branch: ExistingSearchInitializationBranch,
    pub(crate) missing: [ExistingSearchInitializationBlocker; 3],
}

#[derive(Debug)]
pub(crate) enum ExistingSearchInitializationError {
    CustodyClosed,
    Catalogue(SearchCatalogueError),
    AmbiguousMarker,
    Storage(rusqlite::Error),
}
impl From<rusqlite::Error> for ExistingSearchInitializationError {
    fn from(error: rusqlite::Error) -> Self {
        Self::Storage(error)
    }
}

impl SearchNormalizationCustody<'_> {
    /// Existing custody owns the actual registered scalar and exclusive
    /// connection borrow. The underlying transaction never leaves this
    /// method, and catalogue plus marker are read on its one snapshot.
    pub(crate) fn observe_existing_initialization(
        &self,
    ) -> Result<ExistingSearchInitializationObservation, ExistingSearchInitializationError> {
        use ExistingSearchInitializationBlocker::*;
        use ExistingSearchInitializationBranch::*;
        use ExistingSearchInitializationError::*;
        let transaction = self.transaction.as_ref().ok_or(CustodyClosed)?;
        let catalogue = observe_search_catalogue(transaction).map_err(Catalogue)?;
        let branch = {
            let mut statement = transaction.prepare(MARKER_QUERY)?;
            let mut rows = statement.query([])?;
            let branch = match rows.next()? {
                None => WriterNeeded(WriterNeededReason::MissingMarker),
                Some(row) => match row.get_ref(0)? {
                    // Legacy requires type(value) is str and literal "0"/"1".
                    // No coercion, whitespace trim or alternative value.
                    ValueRef::Text(value) if value == b"0" => {
                        LegacyStructureSkip(ObservedLegacyMarker::ExactZero)
                    }
                    ValueRef::Text(value) if value == b"1" => {
                        LegacyStructureSkip(ObservedLegacyMarker::ExactOne)
                    }
                    _ => WriterNeeded(WriterNeededReason::InvalidMarker),
                },
            };
            if rows.next()?.is_some() {
                return Err(AmbiguousMarker);
            }
            branch
        };
        catalogue.recheck_for(transaction).map_err(Catalogue)?;
        Ok(ExistingSearchInitializationObservation {
            branch,
            missing: [
                MissingActualCorpusSnapshot,
                MissingActualStartupCustody,
                MissingWriterPhaseProof,
            ],
        })
    }
}

#[cfg(test)]
#[path = "search_existing_init_observation_tests.rs"]
pub(crate) mod tests;
