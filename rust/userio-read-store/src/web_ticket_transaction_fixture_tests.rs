//! Test-only conditional ticket delete on an owned disposable SQLite store.
//! Uses the existing exact lookup/proof plan; a consumed fixture row is not a
//! principal, session, credential, or production receipt.
use super::*;
use rusqlite::{params, OptionalExtension};

const TICKET: &str = "tttttttttttttttttttttttttttttttttttttttt";
const VERIFIER: &str = "vvvvvvvvvvvvvvvvvvvvvvvvvvvvvvvvvvvvvvvvvvv";
const CHALLENGE: &str = "7w_YNF9DSfIdPf_pRjSq646_kPr-2-o9NAl16JGghdM";

#[derive(Debug, Eq, PartialEq)]
enum FixtureOutcome {
    FixtureRowConsumed,
    Unavailable,
}

struct OwnedTicketFixture {
    db: Connection,
}

struct Row {
    user_id: String,
    audience: String,
    challenge: String,
    expires_at: f64,
    source_token_id: Option<String>,
}

impl OwnedTicketFixture {
    fn new(audience: &str, challenge: &str, expires_at: f64) -> Self {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(
            "CREATE TABLE web_session_tickets (
             ticket_hash BLOB PRIMARY KEY,user_id TEXT,audience TEXT,
             code_challenge TEXT,expires_at REAL,source_token_id TEXT);",
        ).unwrap();
        db.execute(
            "INSERT INTO web_session_tickets VALUES (?1,'fixture-user',?2,?3,?4,NULL)",
            params![credential_digest(TICKET).as_slice(), audience, challenge, expires_at],
        ).unwrap();
        Self { db }
    }

    fn attempt(
        &mut self,
        ticket: &str,
        verifier: &str,
        audience: &str,
        now: f64,
        rollback_after_delete: bool,
    ) -> Result<FixtureOutcome, TicketRefusal> {
        use TicketRefusal::*;
        let prepared = prepare_ticket_lookup(ticket, verifier, audience)?;
        if !now.is_finite() {
            return Err(Unavailable);
        }
        let tx = self.db.transaction().map_err(|_| Unavailable)?;
        let connection: &Connection = &tx;
        // Exact legacy strict audience/expiry selection, plus current row
        // fields needed for the stronger same-plan conditional delete.
        let row: Option<Row> = connection.query_row(
            "SELECT user_id,audience,code_challenge,expires_at,source_token_id FROM main.web_session_tickets
             WHERE ticket_hash=?1 AND audience=?2 AND expires_at>?3",
            params![prepared.ticket_digest().as_slice(), prepared.audience(), now],
            |r| Ok(Row { user_id: r.get(0)?, audience: r.get(1)?,
                         challenge: r.get(2)?, expires_at: r.get(3)?, source_token_id: r.get(4)? }),
        ).optional().map_err(|_| Unavailable)?;
        let Some(row) = row else { return Err(InvalidOrExpiredTicket); };
        let observed = VerifiedTicketRow {
            connection,
            ticket_digest: *prepared.ticket_digest(),
            audience: &row.audience,
            user_id: &row.user_id,
            code_challenge: &row.challenge,
            expires_at: row.expires_at,
            source_token_id: row.source_token_id.as_deref(),
        };
        let proof = verify_pkce_proof(&prepared, &row.challenge);
        let plan = plan_ticket_consumption(connection, &prepared,
            TicketLookupObservation::Verified(observed), proof, now)?;
        // Bind all fields from the actual existing private plan; never take
        // a caller-supplied identity or reselect another record after proof.
        let changed = tx.execute(
            "DELETE FROM main.web_session_tickets WHERE ticket_hash=?1 AND audience=?2
             AND user_id=?3 AND code_challenge=?4 AND expires_at=?5 AND expires_at>?6
             AND source_token_id IS NULL",
            params![plan.row.ticket_digest.as_slice(), plan.row.audience, plan.row.user_id,
                    plan.row.code_challenge, plan.row.expires_at, now],
        ).map_err(|_| Unavailable)?;
        // The plan has no committed-receipt API. End its row borrow; only
        // this fixture-local outcome is constructed after a real commit.
        drop(plan);
        if changed != 1 {
            tx.rollback().map_err(|_| Unavailable)?;
            return Err(InvalidOrExpiredTicket);
        }
        if rollback_after_delete {
            tx.rollback().map_err(|_| Unavailable)?;
            return Ok(FixtureOutcome::Unavailable);
        }
        tx.commit().map_err(|_| Unavailable)?;
        Ok(FixtureOutcome::FixtureRowConsumed)
    }

    fn count(&self) -> i64 {
        self.db.query_row("SELECT count(*) FROM main.web_session_tickets", [], |r| r.get(0)).unwrap()
    }
}

#[test]
fn actual_owned_ticket_commit_only_after_commit_and_exact_replay_refusal() {
    let mut store = OwnedTicketFixture::new(AUDIENCE, CHALLENGE, 20.0);
    assert_eq!(store.attempt(&TICKET[..39], VERIFIER, AUDIENCE, 10.0, false),
               Err(TicketRefusal::InvalidOrExpiredTicket));
    assert_eq!(store.attempt(TICKET, &VERIFIER[..42], AUDIENCE, 10.0, false),
               Err(TicketRefusal::InvalidOrExpiredTicket));
    assert_eq!(store.attempt(TICKET, VERIFIER, "https://fixture.invalid", 10.0, false),
               Err(TicketRefusal::AudienceNotAllowed));
    assert_eq!(store.attempt(TICKET, &"w".repeat(43), AUDIENCE, 10.0, false),
               Err(TicketRefusal::InvalidOrExpiredTicket));
    assert_eq!(store.attempt(TICKET, VERIFIER, AUDIENCE, 20.0, false),
               Err(TicketRefusal::InvalidOrExpiredTicket));
    assert_eq!(store.count(), 1);
    assert_eq!(store.attempt(TICKET, VERIFIER, AUDIENCE, 10.0, true),
               Ok(FixtureOutcome::Unavailable));
    assert_eq!(store.count(), 1);
    assert_eq!(store.attempt(TICKET, VERIFIER, AUDIENCE, 10.0, false),
               Ok(FixtureOutcome::FixtureRowConsumed));
    assert_eq!(store.count(), 0);
    assert_eq!(store.attempt(TICKET, VERIFIER, AUDIENCE, 11.0, false),
               Err(TicketRefusal::InvalidOrExpiredTicket));
    assert_eq!(store.count(), 0);
}

#[test]
fn actual_current_row_audience_and_challenge_never_turn_into_consume() {
    let mut wrong_audience = OwnedTicketFixture::new("https://fixture.invalid", CHALLENGE, 20.0);
    assert_eq!(wrong_audience.attempt(TICKET, VERIFIER, AUDIENCE, 10.0, false),
               Err(TicketRefusal::InvalidOrExpiredTicket));
    assert_eq!(wrong_audience.count(), 1);
    let mut wrong_challenge = OwnedTicketFixture::new(AUDIENCE, &"w".repeat(43), 20.0);
    assert_eq!(wrong_challenge.attempt(TICKET, VERIFIER, AUDIENCE, 10.0, false),
               Err(TicketRefusal::InvalidOrExpiredTicket));
    assert_eq!(wrong_challenge.count(), 1);
    let mut malformed_challenge = OwnedTicketFixture::new(AUDIENCE, "x", 20.0);
    assert_eq!(malformed_challenge.attempt(TICKET, VERIFIER, AUDIENCE, 10.0, false),
               Err(TicketRefusal::Unavailable));
    assert_eq!(malformed_challenge.count(), 1);
}

#[test]
fn linked_ticket_fails_closed_without_consumption() {
    let mut store = OwnedTicketFixture::new(AUDIENCE, CHALLENGE, 20.0);
    store.db.execute("UPDATE web_session_tickets SET source_token_id='fixture-source'", []).unwrap();
    assert_eq!(store.attempt(TICKET, VERIFIER, AUDIENCE, 10.0, false), Err(TicketRefusal::Unavailable));
    assert_eq!(store.count(), 1);
}
