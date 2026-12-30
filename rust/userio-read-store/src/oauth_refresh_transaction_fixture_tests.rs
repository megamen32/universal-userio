//! Test-only owned SQLite transaction witness for old-refresh CAS plus inert
//! replacement metadata receipts. No replacement token values, hashes,
//! generation, real client authentication, grants or production write path.
use super::*;
use rusqlite::{params, Connection, OptionalExtension, Transaction};

const OLD_DIGEST: [u8; 32] = [17; 32]; // fixed inert fixture metadata, no token

struct Fixture {
    db: Connection,
}

struct Row {
    id: String,
    owner: String,
    client: String,
    scope: String,
    kind: String,
    token_type: String,
    revoked: Option<f64>,
    expiry: f64,
}

struct ReceiptRow {
    owner: String,
    client: String,
    scope: String,
    kind: String,
    token_type: String,
    expiry: f64,
    revoked: Option<f64>,
}

impl ReceiptRow {
    fn observation(&self, rows: u64) -> ReplacementReceipt<'_> {
        ReplacementReceipt {
            rows, owner_id: &self.owner, client_id: &self.client, scope: &self.scope,
            kind: &self.kind, token_type: &self.token_type, expires_at: self.expiry,
            revoked: self.revoked.is_some(),
        }
    }
}

fn read_receipt(tx: &Transaction<'_>, id: &str) -> rusqlite::Result<ReceiptRow> {
    tx.query_row(
        "SELECT owner_id,client_id,scope,kind,token_type,expires_at,revoked_at
         FROM main.fixture_replacement_metadata WHERE id=?1",
        params![id], |r| Ok(ReceiptRow {
            owner: r.get(0)?, client: r.get(1)?, scope: r.get(2)?, kind: r.get(3)?,
            token_type: r.get(4)?, expiry: r.get(5)?, revoked: r.get(6)?,
        }),
    )
}

impl Fixture {
    fn new(second_receipt_collision: bool) -> Self {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(
            "CREATE TABLE oauth_clients (id TEXT PRIMARY KEY);
             INSERT INTO oauth_clients VALUES('fixture-client');
             CREATE TABLE api_tokens (id TEXT PRIMARY KEY,user_id TEXT,token_hash BLOB UNIQUE,
              oauth_client_id TEXT,scope TEXT,kind TEXT,token_type TEXT,revoked_at REAL,expires_at REAL);
             CREATE TABLE fixture_replacement_metadata (
              id TEXT PRIMARY KEY,owner_id TEXT,client_id TEXT,scope TEXT,kind TEXT,
              token_type TEXT,expires_at REAL,revoked_at REAL);"
        ).unwrap();
        db.execute(
            "INSERT INTO api_tokens VALUES ('fixture-old','fixture-owner',?1,'fixture-client',
             'userio','oauth','refresh',NULL,20)", params![OLD_DIGEST.as_slice()],
        ).unwrap();
        // Force a real constraint failure on the *second* inert receipt.
        // This is a fixed collision in the disposable fixture, not a token ID.
        if second_receipt_collision {
            db.execute(
                "INSERT INTO fixture_replacement_metadata VALUES
                 ('fixture-refresh-metadata','unrelated-fixture','unrelated-fixture',
                  'userio','oauth','refresh',1,NULL)", [],
            ).unwrap();
        }
        Self { db }
    }

    fn attempt(&mut self, requested_client: &str, now: f64) -> Result<RotationStatus, Refusal> {
        if !now.is_finite() {
            return Err(Refusal::Unavailable);
        }
        let tx = self.db.transaction().map_err(|_| Refusal::Unavailable)?;
        // Fixed synthetic current registered-client metadata, no real auth.
        let id: Option<String> = tx.query_row(
            "SELECT id FROM main.oauth_clients WHERE id=?1 COLLATE BINARY",
            params![requested_client], |r| r.get(0),
        ).optional().map_err(|_| Refusal::Unavailable)?;
        let Some(id) = id else { return Err(Refusal::InvalidGrant); };
        let request = VerifiedRefreshRequest { client_id: &id, now };
        let row: Option<Row> = tx.query_row(
            "SELECT id,user_id,oauth_client_id,scope,kind,token_type,revoked_at,expires_at
             FROM main.api_tokens WHERE token_hash=?1 AND kind='oauth'
             AND token_type='refresh' AND revoked_at IS NULL AND expires_at>?2",
            params![OLD_DIGEST.as_slice(), now], |r| Ok(Row {
                id: r.get(0)?, owner: r.get(1)?, client: r.get(2)?, scope: r.get(3)?,
                kind: r.get(4)?, token_type: r.get(5)?, revoked: r.get(6)?, expiry: r.get(7)?,
            }),
        ).optional().map_err(|_| Refusal::Unavailable)?;
        let Some(row) = row else { return Err(Refusal::InvalidGrant); };
        let matched = MatchedRefreshRow {
            request: &request, id: &row.id, owner_id: &row.owner, client_id: &row.client,
            scope: &row.scope, kind: &row.kind, token_type: &row.token_type,
            revoked: row.revoked.is_some(), expires_at: row.expiry,
        };
        let plan = plan_rotation(Some(&request), Lookup::Matched(matched))?;
        let revoked = tx.execute(
            "UPDATE main.api_tokens SET revoked_at=?1 WHERE id=?2 AND token_hash=?3
             AND revoked_at IS NULL AND expires_at=?4 AND expires_at>?1
             AND user_id=?5 AND oauth_client_id=?6 AND scope=?7 AND kind='oauth' AND token_type='refresh'",
            params![now, row.id, OLD_DIGEST.as_slice(), row.expiry, row.owner, row.client, row.scope],
        ).map_err(|_| Refusal::Unavailable)?;
        if revoked != 1 {
            tx.rollback().map_err(|_| Refusal::Unavailable)?;
            return Ok(status(&plan, CommitObservation::LostRace));
        }
        // Inert metadata table has deliberately NO token/hash/credential
        // column. Receipts witness atomic metadata only, not token issuance.
        let insert = |id, kind, expiry| tx.execute(
            "INSERT INTO main.fixture_replacement_metadata VALUES (?1,?2,?3,?4,'oauth',?5,?6,NULL)",
            params![id, row.owner, row.client, row.scope, kind, expiry],
        );
        let access_count = insert("fixture-access-metadata", "access", plan.access_expires_at);
        let refresh_count = insert("fixture-refresh-metadata", "refresh", plan.refresh_expires_at);
        let (Ok(access_count), Ok(refresh_count)) = (access_count, refresh_count) else {
            tx.rollback().map_err(|_| Refusal::Unavailable)?;
            return Ok(status(&plan, CommitObservation::Unavailable));
        };
        if access_count != 1 || refresh_count != 1 {
            tx.rollback().map_err(|_| Refusal::Unavailable)?;
            return Ok(status(&plan, CommitObservation::Unavailable));
        }
        let access = read_receipt(&tx, "fixture-access-metadata").map_err(|_| Refusal::Unavailable)?;
        let refresh = read_receipt(&tx, "fixture-refresh-metadata").map_err(|_| Refusal::Unavailable)?;
        let access = access.observation(access_count as u64);
        let refresh = refresh.observation(refresh_count as u64);
        // Refuse inconsistent metadata prior to commit. Existing plan receipt
        // predicate remains the authoritative exact metadata check.
        if !plan.exact_replacement(&access, "access", plan.access_expires_at)
            || !plan.exact_replacement(&refresh, "refresh", plan.refresh_expires_at)
        {
            tx.rollback().map_err(|_| Refusal::Unavailable)?;
            return Ok(status(&plan, CommitObservation::Unavailable));
        }
        tx.commit().map_err(|_| Refusal::Unavailable)?;
        Ok(status(&plan, CommitObservation::Committed {
            plan: &plan, revoked_rows: revoked as u64, access, refresh,
        }))
    }

    fn revoked(&self) -> Option<f64> {
        self.db.query_row("SELECT revoked_at FROM main.api_tokens", [], |r| r.get(0)).unwrap()
    }

    fn count_metadata(&self) -> i64 {
        self.db.query_row("SELECT count(*) FROM main.fixture_replacement_metadata", [], |r| r.get(0)).unwrap()
    }
}

#[test]
fn actual_owned_refresh_metadata_atomic_commit_replay_and_refusals() {
    let mut store = Fixture::new(false);
    assert_eq!(store.attempt("other-fixture", 10.0), Err(Refusal::InvalidGrant));
    assert_eq!(store.attempt("fixture-client", 20.0), Err(Refusal::InvalidGrant));
    assert_eq!(store.revoked(), None);
    assert_eq!(store.count_metadata(), 0);
    assert_eq!(store.attempt("fixture-client", 10.0), Ok(RotationStatus::ExactRecordsCommitted));
    assert_eq!(store.revoked(), Some(10.0));
    assert_eq!(store.count_metadata(), 2);
    assert_eq!(store.attempt("fixture-client", 11.0), Err(Refusal::InvalidGrant));
    assert_eq!(store.count_metadata(), 2);
}

#[test]
fn real_second_metadata_constraint_failure_rolls_back_old_cas_and_first_insert() {
    let mut store = Fixture::new(true);
    assert_eq!(store.revoked(), None);
    assert_eq!(store.count_metadata(), 1);
    assert_eq!(store.attempt("fixture-client", 10.0), Ok(RotationStatus::Unavailable));
    assert_eq!(store.revoked(), None);
    assert_eq!(store.count_metadata(), 1);
    let unrelated: String = store.db.query_row(
        "SELECT owner_id FROM main.fixture_replacement_metadata", [], |r| r.get(0)
    ).unwrap();
    assert_eq!(unrelated, "unrelated-fixture");
    let first: i64 = store.db.query_row(
        "SELECT count(*) FROM main.fixture_replacement_metadata WHERE id='fixture-access-metadata'",
        [], |r| r.get(0),
    ).unwrap();
    assert_eq!(first, 0);
}
