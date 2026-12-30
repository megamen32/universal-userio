//! Test-only composition of the reviewed typed code-exchange plan with
//! actual SHA-256/base64url/constant-time proof and a disposable read-only
//! synthetic SQLite lookup. No client verifier, consume or issuance adapter.
use super::*;
use crate::private_token_digest::credential_digest;
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
use rusqlite::{params, Connection};
use serde_json::Value;
use subtle::ConstantTimeEq;

struct ReadRow {
    owner: String,
    client: String,
    redirect: String,
    challenge: Option<String>,
    scope: String,
    expires_at: f64,
    used_at: Option<f64>,
}

/// This fixture owns its memory connection. No path, external connection or
/// caller-supplied identity can enter the test-only read implementation.
struct FixtureCodeDb {
    db: Connection,
}

impl FixtureCodeDb {
    fn new(case: &Value) -> Self {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(
            "CREATE TABLE oauth_authorization_codes (
                 code_hash BLOB PRIMARY KEY, user_id TEXT, client_id TEXT,
                 redirect_uri TEXT, code_challenge TEXT, scope TEXT,
                 expires_at REAL, used_at REAL);",
        ).unwrap();
        db.execute(
            "INSERT INTO oauth_authorization_codes VALUES (?1,'fixture-owner',?2,?3,?4,?5,?6,?7)",
            params![
                credential_digest(case["code"].as_str().unwrap()).as_slice(),
                case["row_client"].as_str().unwrap(),
                case["row_redirect"].as_str().unwrap(),
                case["challenge"].as_str(),
                case["scope"].as_str().unwrap(),
                case["expires"].as_f64().unwrap(),
                case["used_at"].as_f64(),
            ],
        ).unwrap();
        db.pragma_update(None, "query_only", true).unwrap();
        Self { db }
    }

    fn verify(
        &self,
        lookup: &LookupRequired<'_>,
        code: &str,
        verifier: &str,
    ) -> Result<Status, Refusal> {
        verify_on_fixture(&self.db, lookup, code, verifier)
    }

    fn used_at(&self) -> Option<f64> {
        self.db.query_row("SELECT used_at FROM main.oauth_authorization_codes", [], |row| row.get(0)).unwrap()
    }
}


// Called only with the owned synthetic fixture, or the database referenced
// by an actual same-store fictional registered-client match below.
fn verify_on_fixture(
    db: &Connection,
    lookup: &LookupRequired<'_>,
    code: &str,
    verifier: &str,
) -> Result<Status, Refusal> {
    // The existing plan has already checked a fictional client/registered
    // redirect and presence. This binding must match that exact plan.
    if code.is_empty()
        || !lookup.request.code_present
        || (!verifier.is_empty()) != (lookup.request.verifier == VerifierPresence::Present)
    {
        return Err(Refusal::Unavailable);
    }
    let digest = credential_digest(code);
    let mut stmt = db.prepare(
        "SELECT user_id,client_id,redirect_uri,code_challenge,scope,expires_at,used_at
         FROM main.oauth_authorization_codes WHERE code_hash=?1",
    ).map_err(|_| Refusal::Unavailable)?;
    let mut rows = stmt.query(params![digest.as_slice()]).map_err(|_| Refusal::Unavailable)?;
    let Some(row) = rows.next().map_err(|_| Refusal::Unavailable)? else {
        return Err(Refusal::InvalidGrant);
    };
    let row = ReadRow {
        owner: row.get(0).map_err(|_| Refusal::Unavailable)?,
        client: row.get(1).map_err(|_| Refusal::Unavailable)?,
        redirect: row.get(2).map_err(|_| Refusal::Unavailable)?,
        challenge: row.get(3).map_err(|_| Refusal::Unavailable)?,
        scope: row.get(4).map_err(|_| Refusal::Unavailable)?,
        expires_at: row.get(5).map_err(|_| Refusal::Unavailable)?,
        used_at: row.get(6).map_err(|_| Refusal::Unavailable)?,
    };
    if rows.next().map_err(|_| Refusal::Unavailable)?.is_some() {
        return Err(Refusal::Unavailable);
    }

    let stored = row.challenge.as_deref().unwrap_or("");
    let matched = MatchedCodeRow {
        lookup,
        owner_id: &row.owner,
        client_id: &row.client,
        redirect_uri: &row.redirect,
        scope: &row.scope,
        used: row.used_at.is_some(),
        expires_at: row.expires_at,
        challenge: if stored.is_empty() {
            StoredChallengePresence::NoneOrEmpty
        } else {
            StoredChallengePresence::Nonempty
        },
    };
    // OAuth token() hashes any nonempty UTF-8 verifier, unlike the bridge
    // ticket's separate shape restrictions. Legacy compare_digest on
    // str rejects non-ASCII stored challenge, never turns it into a match.
    let computed = if verifier.is_empty() {
        String::new()
    } else {
        URL_SAFE_NO_PAD.encode(credential_digest(verifier))
    };
    let comparison = if !stored.is_ascii() {
        Comparison::Unavailable
    } else if bool::from(stored.as_bytes().ct_eq(computed.as_bytes())) {
        Comparison::Matched
    } else {
        Comparison::Mismatch
    };
    let proof = ProofObservation { lookup, row: &matched, comparison };
    let plan = plan_consumption(lookup, CodeLookup::Matched(&matched), Some(proof))?;
    // Never attempt consumption. A repeat read is not proof of issuance.
    Ok(status(&plan, ConsumeObservation::NotAttempted))
}

fn label(result: Result<Status, Refusal>) -> &'static str {
    match result {
        Ok(Status::ConsumeRequired) => "consume_required",
        Err(Refusal::InvalidGrant) => "invalid_grant",
        Err(Refusal::VerifierRequired) => "verifier_required",
        Err(Refusal::Unavailable) => "unavailable",
        _ => panic!("unexpected read result"),
    }
}

#[test]
fn exact_fictional_code_reads_and_proof_use_existing_typed_plan() {
    let cases: Value = serde_json::from_str(include_str!(
        "../tests/fixtures/oauth_code_read.json"
    )).unwrap();
    for case in cases.as_array().unwrap() {
        let db = FixtureCodeDb::new(case);
        assert!(db.db.pragma_query_value(None, "query_only", |row| row.get::<_, bool>(0)).unwrap());
        let client = VerifiedClient {
            id: "fixture-client",
            method: if case["public"] == true { AuthMethod::PublicNone } else { AuthMethod::ConfidentialBasic },
            registered_redirects: &["https://fixture.invalid/callback"],
        };
        let verifier = case["attempt_verifier"].as_str().unwrap();
        let code = case["attempt_code"].as_str().unwrap();
        let request = ExchangeRequest {
            client: ClientObservation::Verified(&client),
            redirect_uri: case["requested_redirect"].as_str().unwrap(),
            code_present: !code.is_empty(),
            verifier: if verifier.is_empty() { VerifierPresence::Absent } else { VerifierPresence::Present },
        };
        let verify = || match plan_lookup(&request, 10.0) {
            Ok(lookup) => db.verify(&lookup, code, verifier),
            Err(error) => Err(error),
        };
        let before = db.used_at();
        let expected = case["expected"].as_str().unwrap();
        assert_eq!(label(verify()), expected, "{}", case["name"]);
        assert_eq!(label(verify()), expected, "repeat {}", case["name"]);
        assert_eq!(db.used_at(), before);
    }
}

#[test]
fn raw_read_must_match_exact_existing_plan_presence() {
    let cases: Value = serde_json::from_str(include_str!(
        "../tests/fixtures/oauth_code_read.json"
    )).unwrap();
    let db = FixtureCodeDb::new(&cases[0]);
    let client = VerifiedClient {
        id: "fixture-client", method: AuthMethod::PublicNone,
        registered_redirects: &["https://fixture.invalid/callback"],
    };
    let request = ExchangeRequest {
        client: ClientObservation::Verified(&client), code_present: true,
        redirect_uri: "https://fixture.invalid/callback", verifier: VerifierPresence::Present,
    };
    let lookup = plan_lookup(&request, 10.0).unwrap();
    assert_eq!(db.verify(&lookup, "fictional-code", ""), Err(Refusal::Unavailable));
    assert_eq!(db.verify(&lookup, "", "fictional-é"), Err(Refusal::Unavailable));
    assert_eq!(db.used_at(), None);
}

/// The same-store proof, not an independently built client/lookup, is the
/// only input to this fixture composition. Construct the existing plan from
/// exact matched metadata and immediately perform the read on its store.
fn verify_after_client_proof(
    proof: &crate::oauth_client_read_fixture_tests::VerifiedFixtureClient<'_>,
    redirect_uri: &str,
    code: &str,
    verifier: &str,
    now: f64,
) -> Result<Status, Refusal> {
    use crate::oauth_client_read_fixture_tests::ClientMethod;
    let redirects: Vec<&str> = proof.registered_redirects().iter().map(String::as_str).collect();
    let client = VerifiedClient {
        id: proof.id(),
        method: match proof.method() {
            ClientMethod::PublicNone => AuthMethod::PublicNone,
            ClientMethod::ConfidentialBasic => AuthMethod::ConfidentialBasic,
            ClientMethod::ConfidentialPost => AuthMethod::ConfidentialPost,
        },
        registered_redirects: &redirects,
    };
    let request = ExchangeRequest {
        client: ClientObservation::Verified(&client), code_present: !code.is_empty(),
        redirect_uri, verifier: if verifier.is_empty() { VerifierPresence::Absent } else { VerifierPresence::Present },
    };
    let lookup = plan_lookup(&request, now)?;
    verify_on_fixture(proof.read_connection(), &lookup, code, verifier)
}

#[test]
fn matched_client_proof_supplies_code_plan_on_its_exact_owned_store() {
    use crate::oauth_client_read_fixture_tests::FixtureClientDb;
    let cases: Value = serde_json::from_str(include_str!(
        "../tests/fixtures/oauth_client_read.json"
    )).unwrap();
    let case = cases.as_array().unwrap().iter().find(|c| c["name"] == "public_no_secret").unwrap();
    let db = FixtureClientDb::new_with_read_rows(case);
    // A client proof can only come from the actual fixture lookup/hash check.
    assert!(db.authenticate("fixture-client", Some("fictional-unexpected")).is_err());
    let proof = db.authenticate("fixture-client", None).unwrap();
    let uri = "https://fixture.invalid/callback?a=1";
    assert_eq!(
        verify_after_client_proof(&proof, uri, "fictional-combined-code", "fictional-combined-verifier-é", 10.0),
        Ok(Status::ConsumeRequired)
    );
    assert_eq!(
        verify_after_client_proof(&proof, uri, "fictional-combined-code", "fictional-wrong", 10.0),
        Err(Refusal::InvalidGrant)
    );
    assert_eq!(
        verify_after_client_proof(&proof, uri, "fictional-combined-code", "", 10.0),
        Err(Refusal::VerifierRequired)
    );
    assert_eq!(
        verify_after_client_proof(&proof, "https://fixture.invalid/other", "fictional-combined-code", "fictional-combined-verifier-é", 10.0),
        Err(Refusal::InvalidGrant)
    );
    let conn = proof.read_connection();
    let used: Option<f64> = conn.query_row(
        "SELECT used_at FROM main.oauth_authorization_codes", [], |row| row.get(0)
    ).unwrap();
    assert_eq!(used, None);
}
