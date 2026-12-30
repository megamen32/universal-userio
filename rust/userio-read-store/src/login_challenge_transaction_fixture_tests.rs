//! Test-only owned email challenge transaction witness, now a child of the
//! relocated private login_challenge_plan. Actual fictional SQL/PBKDF2
//! supplies its exact scope, candidate, proof and committed observation.
//! No identity lookup, OTP issuance, session, user, mailer, public route or
//! permission effect. The production trusted adapters remain unbound.
use super::*;

use ring::pbkdf2;
use rusqlite::{params, Connection};
use serde_json::Value;
use std::num::NonZeroU32;
use subtle::ConstantTimeEq;
use unicode_general_category::{get_general_category, GeneralCategory};

const DESTINATION: &str = "fictional@example.invalid";
const MATCH: &str = "123456";
const ITERATIONS: u32 = 120_000;
const LIMIT: i64 = 2;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum FixtureOutcome {
    Denied,
    Unavailable,
    AttemptsCommitted,
    ConsumePrerequisiteCommitted,
}

#[derive(Clone, Copy)]
pub(crate) enum FixtureFailure {
    None,
    Bump,
    Consume,
}

struct CandidateRow {
    id: String,
    salt: Vec<u8>,
    hash: Vec<u8>,
    created: f64,
    expires: f64,
    attempts: i64,
    request_ip: String,
}

pub(crate) struct OwnedChallengeFixture {
    db: Connection,
    lookup_reads: usize,
}

fn bytes(value: &Value) -> Vec<u8> {
    value.as_array().unwrap().iter().map(|n| n.as_u64().unwrap() as u8).collect()
}

fn fixed_hashes() -> (Vec<u8>, Vec<u8>, Vec<u8>, Vec<u8>) {
    let v: Value = serde_json::from_str(include_str!(
        "../tests/fixtures/login_challenge_transaction.json"
    )).unwrap();
    (bytes(&v["salt"]), bytes(&v["match_hash"]), bytes(&v["other_hash"]), bytes(&v["unicode_hash"]))
}

impl OwnedChallengeFixture {
    fn new(failure: FixtureFailure) -> Self {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(
            "CREATE TABLE login_challenges (
             id TEXT PRIMARY KEY,channel TEXT NOT NULL,destination TEXT NOT NULL,
             code_hash BLOB NOT NULL,salt BLOB NOT NULL,created_at REAL NOT NULL,
             expires_at REAL NOT NULL,consumed_at REAL,attempts INTEGER NOT NULL,
             request_ip TEXT NOT NULL);",
        ).unwrap();
        let (salt, matched, other, _) = fixed_hashes();
        for (id, destination, channel, hash, created, expires, consumed, attempts) in [
            ("newest", DESTINATION, "email", &other, 8, 20, None, 2),
            ("match", DESTINATION, "email", &matched, 7, 10, None, 0),
            ("older", DESTINATION, "email", &other, 6, 20, None, 0),
            ("old4", DESTINATION, "email", &other, 5, 20, None, 1),
            ("old5", DESTINATION, "email", &other, 4, 20, None, 0),
            ("sixth", DESTINATION, "email", &other, 3, 20, None, 0),
            ("expired", DESTINATION, "email", &matched, 9, 9, None, 0),
            ("consumed", DESTINATION, "email", &matched, 10, 20, Some(1), 0),
            ("foreign", "other@example.invalid", "email", &matched, 11, 20, None, 0),
            ("other-channel", DESTINATION, "telegram", &matched, 12, 20, None, 0),
        ] {
            db.execute(
                "INSERT INTO login_challenges VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,'fictional-address')",
                params![id, channel, destination, hash, salt, created, expires, consumed, attempts],
            ).unwrap();
        }
        // Real SQLite constraint-style injected errors inside the owned
        // fixture, never a production trigger or real user challenge.
        match failure {
            FixtureFailure::None => (),
            FixtureFailure::Bump => db.execute_batch(
                "CREATE TRIGGER fixture_abort BEFORE UPDATE OF attempts ON login_challenges
                 WHEN OLD.id='older' BEGIN SELECT RAISE(ABORT,'fictional rollback'); END;"
            ).unwrap(),
            FixtureFailure::Consume => db.execute_batch(
                "CREATE TRIGGER fixture_abort BEFORE UPDATE OF consumed_at ON login_challenges
                 WHEN OLD.id='match' BEGIN SELECT RAISE(ABORT,'fictional rollback'); END;"
            ).unwrap(),
        }
        Self { db, lookup_reads: 0 }
    }

    /// Seed only this newly-owned memory database before attempting a
    /// challenge. The supplied test closure has no external DB access here.
    pub(crate) fn new_with_identity_seed(
        failure: FixtureFailure,
        seed: impl FnOnce(&Connection),
    ) -> Self {
        let fixture = Self::new(failure);
        seed(&fixture.db);
        fixture
    }

    fn attempt(&mut self, enabled: bool, destination: &str, code: &str, now: f64) -> FixtureOutcome {
        self.attempt_inner(enabled, destination, code, now, None)
    }

    /// The observer receives only a committed fictional row selected by the
    /// existing typed plan and this same database, frozen read-only.
    /// No observation on refusal, attempts-only commit, or rollback.
    pub(crate) fn attempt_then_observe(
        &mut self, enabled: bool, destination: &str, code: &str, now: f64,
        observer: &mut dyn FnMut(&Connection, &str, &str, f64),
    ) -> FixtureOutcome {
        self.attempt_inner(enabled, destination, code, now, Some(observer))
    }

    fn attempt_inner(
        &mut self, enabled: bool, destination: &str, code: &str, now: f64,
        observer: Option<&mut dyn FnMut(&Connection, &str, &str, f64)>,
    ) -> FixtureOutcome {
        use FixtureOutcome::*;
        // Only this pre-normalized fictional scope is eligible. A full email
        // normalization adapter is not implemented here. Legacy Python \d is
        // Unicode decimal, not ASCII-only; test witnessed decimal inputs.
        let shape = if destination == DESTINATION && code.chars().count() == 6
            && code.chars().all(|c| get_general_category(c) == GeneralCategory::DecimalNumber)
        {
            InputShape::Valid
        } else {
            InputShape::Invalid
        };
        let scope = EmailScope { destination, request_ip: "fictional-address" };
        let request = VerificationRequest { scope: &scope, shape };
        match plan_candidate_read(enabled, &request) {
            CandidateReadPlan::Denied => return Denied,
            CandidateReadPlan::Unverified => return Unavailable,
            CandidateReadPlan::CandidatesRequired => (),
        }
        // Request-rate limits are independent from this verified challenge
        // witness. Only existing max_attempts is consulted by verification.
        let limits = Limits {
            destination_window: 10.0, ip_window: 20.0, per_destination: 2,
            per_ip: 3, max_attempts: LIMIT as u64,
        };
        if !now.is_finite() {
            return Unavailable;
        }
        self.lookup_reads += 1;
        let Ok(tx) = self.db.transaction() else { return Unavailable; };
        let candidates: rusqlite::Result<Vec<CandidateRow>> = (|| {
            let mut query = tx.prepare(
                "SELECT id,salt,code_hash,created_at,expires_at,attempts,request_ip
                 FROM main.login_challenges
                 WHERE channel='email' AND destination=?1 AND consumed_at IS NULL AND expires_at>=?2
                 ORDER BY created_at DESC LIMIT 5",
            )?;
            let rows = query.query_map(params![destination, now], |r| Ok(CandidateRow {
                id: r.get(0)?, salt: r.get(1)?, hash: r.get(2)?, created: r.get(3)?,
                expires: r.get(4)?, attempts: r.get(5)?, request_ip: r.get(6)?,
            }))?;
            rows.collect()
        })();
        let Ok(rows) = candidates else { return Unavailable; };
        let mut candidates = Vec::with_capacity(rows.len());
        for row in &rows {
            let Ok(attempts) = u64::try_from(row.attempts) else { return Unavailable; };
            candidates.push(Candidate {
                scope: &scope, id: &row.id, created_at: row.created,
                expires_at: row.expires, consumed: false, attempts,
            });
        }
        // Complete same-query observations, but evaluate proof lazily as
        // legacy does. Exhausted rows and rows after the first real match
        // have no comparison; the existing plan never relies on them.
        let mut matched = false;
        let mut observations = Vec::with_capacity(candidates.len());
        for (row, candidate) in rows.iter().zip(&candidates) {
            let comparison = if matched || candidate.attempts >= limits.max_attempts {
                Comparison::Unavailable
            } else {
                let mut actual = [0u8; 32];
                pbkdf2::derive(pbkdf2::PBKDF2_HMAC_SHA256,
                    NonZeroU32::new(ITERATIONS).unwrap(), &row.salt, code.as_bytes(), &mut actual);
                if bool::from(actual.as_slice().ct_eq(row.hash.as_slice())) {
                    matched = true;
                    Comparison::Match
                } else {
                    Comparison::Mismatch
                }
            };
            observations.push(Observation {
                request: &request, candidate, comparison, consumption: Consumption::NotAttempted,
            });
        }
        match plan_verification(enabled, &request, &limits, now, &candidates, &observations) {
            VerifyPlan::ConsumeRequired(chosen) => {
                let Some(index) = candidates.iter().position(|row| std::ptr::eq(row, chosen)) else {
                    return Unavailable;
                };
                let row = &rows[index];
                // Exact current selected row eligibility under the transaction.
                // Legacy consumes by id+unconsumed; this stronger fixture CAS
                // refuses changed scope/attempts/expiry/hash instead of granting.
                let changed = tx.execute(
                    "UPDATE main.login_challenges SET consumed_at=?1
                     WHERE id=?2 AND channel='email' AND destination=?3 AND consumed_at IS NULL
                     AND expires_at=?4 AND expires_at>=?1 AND attempts=?5 AND attempts<?6
                     AND code_hash=?7 AND salt=?8 AND created_at=?9 AND request_ip=?10",
                    params![now,row.id,destination,row.expires,row.attempts,LIMIT,row.hash,row.salt,
                            row.created,row.request_ip],
                );
                if !matches!(changed, Ok(1)) {
                    let _ = tx.rollback();
                    return Unavailable;
                }
                if tx.commit().is_err() { return Unavailable; }
                // Only a real committed exact-row CAS supplies this existing
                // plan observation; never before commit and never on another row.
                observations[index].consumption = Consumption::Committed;
                match plan_verification(enabled, &request, &limits, now, &candidates, &observations) {
                    VerifyPlan::IdentityLookupRequired(exact_scope) if std::ptr::eq(exact_scope, &scope) => {
                        // Only the existing same-plan committed scope can
                        // request this fictional current-identity observation.
                        if let Some(observer) = observer {
                            if self.db.pragma_update(None, "query_only", true).is_err() {
                                return Unavailable;
                            }
                            observer(&self.db, &row.id, exact_scope.destination, now);
                        }
                        ConsumePrerequisiteCommitted
                    }
                    _ => Unavailable,
                }
            }
            VerifyPlan::BumpAttemptsRequired(selected) => {
                // The existing plan selects ALL candidates once, including exhausted
                // rows. Apply only those exact pointer-matched returned rows.
                for chosen in selected {
                    let Some(index) = candidates.iter().position(|row| std::ptr::eq(row, chosen)) else {
                        return Unavailable;
                    };
                    let row = &rows[index];
                    let changed = tx.execute(
                        "UPDATE main.login_challenges SET attempts=attempts+1
                         WHERE id=?1 AND channel='email' AND destination=?2 AND consumed_at IS NULL
                         AND expires_at=?3 AND expires_at>=?4 AND attempts=?5
                         AND code_hash=?6 AND salt=?7 AND created_at=?8 AND request_ip=?9",
                        params![row.id,destination,row.expires,now,row.attempts,row.hash,row.salt,row.created,row.request_ip],
                    );
                    if !matches!(changed, Ok(1)) {
                        let _ = tx.rollback();
                        return Unavailable;
                    }
                }
                if tx.commit().is_err() { return Unavailable; }
                AttemptsCommitted
            }
            VerifyPlan::Denied => Denied,
            VerifyPlan::Unverified | VerifyPlan::IdentityLookupRequired(_) => Unavailable,
        }
    }

    fn state(&self) -> Vec<(String, i64, Option<f64>)> {
        let mut query = self.db.prepare(
            "SELECT id,attempts,consumed_at FROM main.login_challenges ORDER BY id"
        ).unwrap();
        let rows = query.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).unwrap();
        rows.collect::<rusqlite::Result<_>>().unwrap()
    }
}

#[test]
fn actual_owned_attempts_are_complete_inclusive_and_limited() {
    let mut store = OwnedChallengeFixture::new(FixtureFailure::None);
    let before = store.state();
    assert_eq!(store.attempt(true, DESTINATION, "invalid", 10.0), FixtureOutcome::Denied);
    assert_eq!(store.attempt(true, "foreign-scope", MATCH, 10.0), FixtureOutcome::Denied);
    assert_eq!(store.lookup_reads, 0);
    assert_eq!(store.state(), before);
    assert_eq!(store.attempt(true, DESTINATION, "000000", 10.0), FixtureOutcome::AttemptsCommitted);
    let after = store.state();
    for ((id, attempts, consumed), (id_after, after_attempts, after_consumed)) in before.iter().zip(&after) {
        assert_eq!(id, id_after);
        let selected = ["newest", "match", "older", "old4", "old5"].contains(&id.as_str());
        assert_eq!(*after_attempts, *attempts + if selected { 1 } else { 0 });
        assert_eq!(after_consumed, consumed);
    }
    assert_eq!(store.attempt(true, DESTINATION, "000000", 10.0), FixtureOutcome::AttemptsCommitted);
    // After both failures the only matching row is now exhausted, no consume.
    assert_eq!(store.attempt(true, DESTINATION, MATCH, 10.0), FixtureOutcome::AttemptsCommitted);
    assert!(store.state().iter().find(|r| r.0 == "match").unwrap().2.is_none());
}

#[test]
fn actual_owned_consume_only_after_commit_and_no_match_afterward() {
    let mut store = OwnedChallengeFixture::new(FixtureFailure::None);
    let before = store.state();
    assert_eq!(store.attempt(true, DESTINATION, MATCH, 10.0), FixtureOutcome::ConsumePrerequisiteCommitted);
    for (old, new) in before.iter().zip(store.state()) {
        if old.0 == "match" {
            assert_eq!(new, ("match".into(), 0, Some(10.0)));
        } else {
            assert_eq!(old, &new);
        }
    }
    assert_eq!(store.attempt(true, DESTINATION, MATCH, 10.0), FixtureOutcome::AttemptsCommitted);
}

#[test]
fn actual_sqlite_abort_rolls_back_bump_or_consume() {
    for (failure, code) in [(FixtureFailure::Bump, "000000"), (FixtureFailure::Consume, MATCH)] {
        let mut store = OwnedChallengeFixture::new(failure);
        let before = store.state();
        assert_eq!(store.attempt(true, DESTINATION, code, 10.0), FixtureOutcome::Unavailable);
        assert_eq!(store.state(), before);
    }
}

#[test]
fn fixed_unicode_decimal_proof_matches_legacy_utf8_digest() {
    let (salt, _, _, expected) = fixed_hashes();
    let code = "١٢٣٤٥٦";
    assert!(code.chars().all(|c| get_general_category(c) == GeneralCategory::DecimalNumber));
    let mut actual = [0; 32];
    pbkdf2::derive(pbkdf2::PBKDF2_HMAC_SHA256, NonZeroU32::new(ITERATIONS).unwrap(),
                   &salt, code.as_bytes(), &mut actual);
    assert!(bool::from(actual.as_slice().ct_eq(expected.as_slice())));
}
