//! Test-only owned disposable SQLite conditional consume witness. Fixed
//! fictional metadata, no real client verifier/issuer, no production entry.
use super::*;
use crate::private_token_digest::credential_digest;
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
use rusqlite::{params, Connection, OptionalExtension};
use subtle::ConstantTimeEq;

const URI: &str = "https://fixture.invalid/callback";
const CODE: &str = "fictional-transaction-code";
const VERIFIER: &str = "fictional-transaction-verifier";

struct Fixture {
    db: Connection,
}

struct Row {
    owner: String,
    client: String,
    redirect: String,
    challenge: String,
    scope: String,
    expires: f64,
    used: Option<f64>,
}

impl Fixture {
    fn new() -> Self {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(
            "CREATE TABLE oauth_clients (id TEXT PRIMARY KEY,redirect_uris TEXT NOT NULL);
             CREATE TABLE oauth_authorization_codes (
                 code_hash BLOB PRIMARY KEY,user_id TEXT,client_id TEXT,redirect_uri TEXT,
                 code_challenge TEXT,scope TEXT,expires_at REAL,used_at REAL);
             INSERT INTO oauth_clients VALUES('fixture-client','[\"https://fixture.invalid/callback\"]');"
        ).unwrap();
        db.execute(
            "INSERT INTO oauth_authorization_codes VALUES (?1,'fixture-owner','fixture-client',?2,?3,'userio',20,NULL)",
            params![credential_digest(CODE).as_slice(), URI, URL_SAFE_NO_PAD.encode(credential_digest(VERIFIER))],
        ).unwrap();
        Self { db }
    }

    fn attempt(
        &mut self,
        requested_client: &str,
        redirect: &str,
        verifier: &str,
        now: f64,
        rollback_after_update: bool,
    ) -> Result<Status, Refusal> {
        let tx = self.db.transaction().map_err(|_| Refusal::Unavailable)?;
        // Fixed synthetic public-client metadata selected in the same store.
        // This is a fixture observation, not runtime client authentication.
        let selected: Option<(String, String)> = tx.query_row(
            "SELECT id,redirect_uris FROM main.oauth_clients WHERE id=?1 COLLATE BINARY",
            params![requested_client], |r| Ok((r.get(0)?, r.get(1)?)),
        ).optional().map_err(|_| Refusal::Unavailable)?;
        let Some((id, redirects)) = selected else {
            return Err(Refusal::InvalidClient);
        };
        let redirects: Vec<String> = serde_json::from_str(&redirects).map_err(|_| Refusal::Unavailable)?;
        let refs: Vec<&str> = redirects.iter().map(String::as_str).collect();
        let client = VerifiedClient { id: &id, method: AuthMethod::PublicNone, registered_redirects: &refs };
        let request = ExchangeRequest {
            client: ClientObservation::Verified(&client), code_present: true, redirect_uri: redirect,
            verifier: if verifier.is_empty() { VerifierPresence::Absent } else { VerifierPresence::Present },
        };
        let lookup = plan_lookup(&request, now)?;
        let digest = credential_digest(CODE);
        let row: Option<Row> = tx.query_row(
            "SELECT user_id,client_id,redirect_uri,code_challenge,scope,expires_at,used_at
             FROM main.oauth_authorization_codes WHERE code_hash=?1",
            params![digest.as_slice()], |r| Ok(Row {
                owner: r.get(0)?, client: r.get(1)?, redirect: r.get(2)?, challenge: r.get(3)?,
                scope: r.get(4)?, expires: r.get(5)?, used: r.get(6)?,
            }),
        ).optional().map_err(|_| Refusal::Unavailable)?;
        let Some(row) = row else { return Err(Refusal::InvalidGrant); };
        let matched = MatchedCodeRow {
            lookup: &lookup, owner_id: &row.owner, client_id: &row.client,
            redirect_uri: &row.redirect, scope: &row.scope, used: row.used.is_some(),
            expires_at: row.expires, challenge: if row.challenge.is_empty() {
                StoredChallengePresence::NoneOrEmpty
            } else { StoredChallengePresence::Nonempty },
        };
        let comparison = if !row.challenge.is_ascii() {
            Comparison::Unavailable
        } else if bool::from(row.challenge.as_bytes().ct_eq(
            URL_SAFE_NO_PAD.encode(credential_digest(verifier)).as_bytes()
        )) {
            Comparison::Matched
        } else { Comparison::Mismatch };
        let proof = ProofObservation { lookup: &lookup, row: &matched, comparison };
        let plan = plan_consumption(&lookup, CodeLookup::Matched(&matched), Some(proof))?;
        // Exact current row CAS (stronger correlation than legacy WHERE
        // code_hash/unused alone). Compare all admitted metadata in the same
        // transaction; never update a different row or stale observation.
        let changed = tx.execute(
            "UPDATE main.oauth_authorization_codes SET used_at=?1
             WHERE code_hash=?2 AND used_at IS NULL AND expires_at=?3 AND expires_at>?1
             AND user_id=?4 AND client_id=?5 AND redirect_uri=?6 AND code_challenge=?7 AND scope=?8",
            params![now, digest.as_slice(), row.expires, row.owner, row.client, row.redirect,
                    row.challenge, row.scope],
        ).map_err(|_| Refusal::Unavailable)?;
        if changed != 1 {
            tx.rollback().map_err(|_| Refusal::Unavailable)?;
            return Ok(status(&plan, ConsumeObservation::LostRace));
        }
        if rollback_after_update {
            tx.rollback().map_err(|_| Refusal::Unavailable)?;
            return Ok(status(&plan, ConsumeObservation::Unavailable));
        }
        tx.commit().map_err(|_| Refusal::Unavailable)?;
        Ok(status(&plan, ConsumeObservation::Committed { plan: &plan, rows: changed as u64 }))
    }

    fn used(&self) -> Option<f64> {
        self.db.query_row("SELECT used_at FROM main.oauth_authorization_codes", [], |r| r.get(0)).unwrap()
    }
}

#[test]
fn actual_owned_code_commit_only_after_commit_and_exact_replay_refusal() {
    let mut store = Fixture::new();
    assert_eq!(store.attempt("other-fixture", URI, VERIFIER, 10.0, false), Err(Refusal::InvalidClient));
    assert_eq!(store.attempt("fixture-client", "https://fixture.invalid/other", VERIFIER, 10.0, false), Err(Refusal::InvalidGrant));
    assert_eq!(store.attempt("fixture-client", URI, "fictional-wrong", 10.0, false), Err(Refusal::InvalidGrant));
    assert_eq!(store.attempt("fixture-client", URI, VERIFIER, 20.0, false), Err(Refusal::InvalidGrant));
    assert_eq!(store.used(), None);
    assert_eq!(store.attempt("fixture-client", URI, VERIFIER, 10.0, true), Ok(Status::Unavailable));
    assert_eq!(store.used(), None);
    assert_eq!(store.attempt("fixture-client", URI, VERIFIER, 10.0, false), Ok(Status::ExactCodeConsumed));
    assert_eq!(store.used(), Some(10.0));
    assert_eq!(store.attempt("fixture-client", URI, VERIFIER, 11.0, false), Err(Refusal::InvalidGrant));
    assert_eq!(store.used(), Some(10.0));
}
