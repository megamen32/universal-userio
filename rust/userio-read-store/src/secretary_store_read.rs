//! Existing private secretary-job list/detail stored projection, with no
//! worker lifecycle or dispatch. The existing HTTP route checks an admitted
//! service account and enabled read capability before invoking the store.
//! This internal query is not route admission and must not be used to replace
//! those checks, add an external caller, or grant access.
use crate::{AdmittedOwner, ReadStore};
use rusqlite::{params, OptionalExtension, Row};
use serde::Serialize;
use serde_json::Value;

#[derive(Debug)]
pub(crate) enum SecretaryReadError {
    InvalidStatus,
    InvalidLimit,
    InvalidJobId,
    NotFound,
    InvalidTimestamp,
    Projection(serde_json::Error),
    Storage(rusqlite::Error),
}

impl From<rusqlite::Error> for SecretaryReadError {
    fn from(error: rusqlite::Error) -> Self {
        Self::Storage(error)
    }
}

#[derive(Serialize)]
struct SecretaryJobRow {
    job_id: String,
    conversation_id: String,
    event_seq: i64,
    triage_request_id: String,
    actor: String,
    source: String,
    account_ref: String,
    peer_id: String,
    message_id: String,
    attempt: i64,
    status: String,
    created_at: f64,
    updated_at: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    parent_job_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    session_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    session_url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    result: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    worker_id: Option<String>,
}

fn optional_text(row: &Row<'_>, name: &str) -> rusqlite::Result<Option<String>> {
    Ok(row
        .get::<_, Option<String>>(name)?
        .filter(|s| !s.is_empty()))
}

fn decode_row(row: &Row<'_>) -> rusqlite::Result<SecretaryJobRow> {
    Ok(SecretaryJobRow {
        job_id: row.get("job_id")?,
        conversation_id: row.get("conversation_id")?,
        event_seq: row.get("event_seq")?,
        triage_request_id: row.get("triage_request_id")?,
        actor: row.get("actor")?,
        source: row.get("source")?,
        account_ref: row.get("account_ref")?,
        peer_id: row.get("peer_id")?,
        message_id: row.get("message_id")?,
        attempt: row.get("attempt")?,
        status: row.get("status")?,
        created_at: row.get("created_at")?,
        updated_at: row.get("updated_at")?,
        parent_job_id: optional_text(row, "parent_job_id")?,
        session_id: optional_text(row, "session_id")?,
        session_url: optional_text(row, "session_url")?,
        result: optional_text(row, "result_text")?,
        error: optional_text(row, "last_error")?,
        worker_id: optional_text(row, "worker_id")?,
    })
}

fn project_row(row: SecretaryJobRow) -> Result<Value, SecretaryReadError> {
    if !row.created_at.is_finite() || !row.updated_at.is_finite() {
        return Err(SecretaryReadError::InvalidTimestamp);
    }
    serde_json::to_value(row).map_err(SecretaryReadError::Projection)
}

fn valid_job_id(job_id: &str) -> bool {
    job_id.strip_prefix("secretary-").is_some_and(|rest| {
        rest.len() == 32
            && rest
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    })
}

impl ReadStore {
    /// Existing owner-scoped lookup with unchanged exact job ID grammar.
    pub(crate) fn secretary_job(
        &self,
        owner: &AdmittedOwner<'_>,
        job_id: &str,
    ) -> Result<Value, SecretaryReadError> {
        if !valid_job_id(job_id) {
            return Err(SecretaryReadError::InvalidJobId);
        }
        let row = self
            .connection
            .query_row(
                include_str!("secretary_store_get.sql"),
                params![owner.user_id(), job_id],
                decode_row,
            )
            .optional()?
            .ok_or(SecretaryReadError::NotFound)?;
        project_row(row)
    }

    /// Existing owner-scoped stored list. Both filters are query values, not
    /// access policy. Preserve created_at ordering (no new tie-break).
    pub(crate) fn secretary_jobs(
        &self,
        owner: &AdmittedOwner<'_>,
        status: &str,
        limit: i64,
    ) -> Result<Vec<Value>, SecretaryReadError> {
        if !matches!(status, "accepted" | "running" | "completed" | "failed") {
            return Err(SecretaryReadError::InvalidStatus);
        }
        if !(1..=100).contains(&limit) {
            return Err(SecretaryReadError::InvalidLimit);
        }
        let mut statement = self
            .connection
            .prepare(include_str!("secretary_store_list.sql"))?;
        let rows = statement.query_map(params![owner.user_id(), status, limit], decode_row)?;
        let mut output = Vec::new();
        for row in rows {
            output.push(project_row(row?)?);
        }
        Ok(output)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rusqlite::Connection;
    use serde_json::json;

    fn fixture() -> ReadStore {
        let connection = Connection::open_in_memory().unwrap();
        connection
            .execute_batch(include_str!("../tests/fixtures/secretary_store_read.sql"))
            .unwrap();
        ReadStore { connection }
    }

    #[test]
    fn exact_existing_list_and_get_reference() {
        let store = fixture();
        let owner = AdmittedOwner::from_admission("fictional-owner").unwrap();
        let expected: Value = serde_json::from_str(include_str!(
            "../tests/fixtures/secretary_store_read_reference.json"
        ))
        .unwrap();
        for (status, limit) in [
            ("accepted", 1),
            ("accepted", 100),
            ("completed", 20),
            ("running", 20),
            ("failed", 20),
        ] {
            let actual = store.secretary_jobs(&owner, status, limit).unwrap();
            assert_eq!(json!(actual), expected[format!("{status}:{limit}")]);
        }
        assert_eq!(
            store
                .secretary_job(&owner, "secretary-aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa")
                .unwrap(),
            expected["get"]
        );
    }

    #[test]
    fn same_id_isolated_and_invalid_inputs_refused() {
        let store = fixture();
        let owner = AdmittedOwner::from_admission("fictional-owner").unwrap();
        let foreign = AdmittedOwner::from_admission("fictional-foreign").unwrap();
        let same = "secretary-aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
        assert_eq!(
            store.secretary_job(&owner, same).unwrap()["conversation_id"],
            "chat-one"
        );
        assert_eq!(
            store.secretary_job(&foreign, same).unwrap()["conversation_id"],
            "foreign-chat"
        );
        assert!(matches!(
            store.secretary_job(&owner, "secretary-dddddddddddddddddddddddddddddddd"),
            Err(SecretaryReadError::NotFound)
        ));
        for bad in [
            "",
            "secretary-AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA",
            "secretary-aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
            "secretary-aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
            "secretary-zzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzz",
        ] {
            assert!(matches!(
                store.secretary_job(&owner, bad),
                Err(SecretaryReadError::InvalidJobId)
            ));
        }
        assert!(matches!(
            store.secretary_jobs(&owner, "unknown", 20),
            Err(SecretaryReadError::InvalidStatus)
        ));
        for bad in [0, 101, -1] {
            assert!(matches!(
                store.secretary_jobs(&owner, "accepted", bad),
                Err(SecretaryReadError::InvalidLimit)
            ));
        }
    }
}

// Private exact conversation anchor metadata, no content or worker.
#[allow(dead_code)]
#[path = "secretary_latest_event_metadata.rs"]
pub(crate) mod latest_event_metadata;

#[path = "secretary_conversation_overview.rs"]
pub(crate) mod overview;

#[path="secretary_deep_mutation.rs"]
pub(crate) mod deep_mutation;

#[path="secretary_worker_progress.rs"]
pub(crate) mod worker_progress;

#[path="secretary_cached_triage.rs"]
pub(crate) mod cached_triage;
