//! Test-only refresh read on the exact owned fixture selected by the actual
//! fictional client proof. Never construct a real authenticated client,
//! revoke a row, issue replacement records, or grant access.
use super::*;
use crate::{
    oauth_client_read_fixture_tests::{FixtureClientDb, VerifiedFixtureClient},
    private_token_digest::credential_digest,
};
use rusqlite::params;
use serde_json::Value;

struct RefreshRow {
    id: String,
    owner: String,
    client: String,
    scope: String,
    kind: String,
    token_type: String,
    revoked: Option<f64>,
    expires: f64,
}

fn read_refresh_plan(
    client: &VerifiedFixtureClient<'_>,
    fictional_refresh: &str,
    now: f64,
) -> Result<RotationStatus, Refusal> {
    if !now.is_finite() {
        return Err(Refusal::Unavailable);
    }
    let request = VerifiedRefreshRequest { client_id: client.id(), now };
    let conn = client.read_connection();
    let digest = credential_digest(fictional_refresh);
    // Exact legacy selection before any UPDATE. Existing plan revalidates
    // kind/type/revocation/expiry/client and current supported scope.
    let mut stmt = conn.prepare(
        "SELECT id,user_id,oauth_client_id,scope,kind,token_type,revoked_at,expires_at
         FROM main.api_tokens WHERE token_hash=?1 AND kind='oauth'
         AND token_type='refresh' AND revoked_at IS NULL AND expires_at>?2",
    ).map_err(|_| Refusal::Unavailable)?;
    let mut rows = stmt.query(params![digest.as_slice(), now]).map_err(|_| Refusal::Unavailable)?;
    let Some(row) = rows.next().map_err(|_| Refusal::Unavailable)? else {
        return Err(Refusal::InvalidGrant);
    };
    let row = RefreshRow {
        id: row.get(0).map_err(|_| Refusal::Unavailable)?,
        owner: row.get(1).map_err(|_| Refusal::Unavailable)?,
        client: row.get(2).map_err(|_| Refusal::Unavailable)?,
        scope: row.get(3).map_err(|_| Refusal::Unavailable)?,
        kind: row.get(4).map_err(|_| Refusal::Unavailable)?,
        token_type: row.get(5).map_err(|_| Refusal::Unavailable)?,
        revoked: row.get(6).map_err(|_| Refusal::Unavailable)?,
        expires: row.get(7).map_err(|_| Refusal::Unavailable)?,
    };
    if rows.next().map_err(|_| Refusal::Unavailable)?.is_some() {
        return Err(Refusal::Unavailable);
    }
    let matched = MatchedRefreshRow {
        request: &request, id: &row.id, owner_id: &row.owner, client_id: &row.client,
        scope: &row.scope, kind: &row.kind, token_type: &row.token_type,
        revoked: row.revoked.is_some(), expires_at: row.expires,
    };
    let plan = plan_rotation(Some(&request), Lookup::Matched(matched))?;
    Ok(status(&plan, CommitObservation::NotAttempted))
}

#[test]
fn actual_client_proof_supplies_refresh_plan_on_its_owned_store_only() {
    let cases: Value = serde_json::from_str(include_str!(
        "../tests/fixtures/oauth_client_read.json"
    )).unwrap();
    let case = cases.as_array().unwrap().iter().find(|c| c["name"] == "public_no_secret").unwrap();
    let db = FixtureClientDb::new_with_read_rows(case);
    // Refused client authentication cannot supply the private fixture proof.
    assert!(db.authenticate("fictional-missing", None).is_err());
    assert!(db.authenticate("fixture-client", Some("fictional-unexpected")).is_err());
    let client = db.authenticate("fixture-client", None).unwrap();
    for _ in 0..2 {
        assert_eq!(
            read_refresh_plan(&client, "fictional-combined-refresh", 10.0),
            Ok(RotationStatus::TransactionRequired)
        );
    }
    assert_eq!(
        read_refresh_plan(&client, "fictional-missing-refresh", 10.0),
        Err(Refusal::InvalidGrant)
    );
    assert_eq!(
        read_refresh_plan(&client, "fictional-combined-refresh", 20.0),
        Err(Refusal::InvalidGrant)
    );
    let revoked: Option<f64> = client.read_connection().query_row(
        "SELECT revoked_at FROM main.api_tokens", [], |row| row.get(0)
    ).unwrap();
    assert_eq!(revoked, None);
}
