//! Test-only owned synthetic client lookup, metadata and proof comparison.
//! No HTTP parser, registration, real credentials or client/principal grant.
//! Future trusted verifier must bind actual registered client provenance to
//! code/refresh admission; this fixture returns only a private observation.
use crate::private_token_digest::credential_digest;
use rusqlite::{params, Connection};
use serde_json::Value;
use std::collections::BTreeSet;
use subtle::ConstantTimeEq;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ClientMethod {
    PublicNone,
    ConfidentialBasic,
    ConfidentialPost,
}

impl ClientMethod {
    fn name(self) -> &'static str {
        match self {
            Self::PublicNone => "none",
            Self::ConfidentialBasic => "client_secret_basic",
            Self::ConfidentialPost => "client_secret_post",
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ClientReadRefusal {
    InvalidClient,
    Unavailable,
}

/// Exactly the existing _client_credentials selection on already extracted
/// inputs. Basic wins unless a nonempty form ID conflicts. No new transport
/// method enforcement: legacy confidential basic and post registrations both
/// compare the selected secret, regardless of which route supplied it.
fn select_credentials<'a>(
    form_id: &'a str,
    form_secret: Option<&'a str>,
    basic: Option<(&'a str, &'a str)>,
) -> Result<(&'a str, Option<&'a str>), ClientReadRefusal> {
    if let Some((id, secret)) = basic {
        if !form_id.is_empty() && form_id != id {
            return Err(ClientReadRefusal::InvalidClient);
        }
        return Ok((id, Some(secret)));
    }
    if form_id.is_empty() {
        return Err(ClientReadRefusal::InvalidClient);
    }
    Ok((form_id, form_secret))
}

/// Private observation from the exact selected fictional row/connection.
/// Does not retain a credential or digest and cannot create an admitted user.
pub(crate) struct VerifiedFixtureClient<'s> {
    store: &'s FixtureClientDb,
    id: String,
    method: ClientMethod,
    registered_redirects: Vec<String>,
}

pub(crate) struct FixtureClientDb {
    db: Connection,
}

impl FixtureClientDb {
    fn new(case: &Value) -> Self {
        Self::new_inner(case, false)
    }

    /// Same owned disposable connection, seeded before query_only. The
    /// code/refresh values are fixed fictional fixture values, never issued.
    pub(crate) fn new_with_read_rows(case: &Value) -> Self {
        Self::new_inner(case, true)
    }

    fn new_inner(case: &Value, with_read_rows: bool) -> Self {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(
            "CREATE TABLE oauth_clients (id TEXT PRIMARY KEY, secret_hash BLOB,
              redirect_uris TEXT NOT NULL, token_endpoint_auth_method TEXT NOT NULL,
              created_at REAL NOT NULL);",
        ).unwrap();
        let digest = case["stored_secret"].as_str().map(|secret| {
            let hash = credential_digest(secret);
            if case["short_hash"] == true { hash[..7].to_vec() } else { hash.to_vec() }
        });
        db.execute(
            "INSERT INTO oauth_clients VALUES ('fixture-client',?1,?2,?3,?4)",
            params![digest, case["redirect_json"].as_str().unwrap(), case["method"].as_str().unwrap(),
                    case["created_at"].as_f64().unwrap()],
        ).unwrap();
        if with_read_rows {
            db.execute_batch(
                "CREATE TABLE oauth_authorization_codes (
                 code_hash BLOB PRIMARY KEY, user_id TEXT, client_id TEXT, redirect_uri TEXT,
                 code_challenge TEXT, scope TEXT, expires_at REAL, used_at REAL);
                 CREATE TABLE api_tokens (id TEXT PRIMARY KEY, user_id TEXT, token_hash BLOB UNIQUE,
                 kind TEXT, token_type TEXT, revoked_at REAL, expires_at REAL, oauth_client_id TEXT, scope TEXT);"
            ).unwrap();
            use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
            let challenge = URL_SAFE_NO_PAD.encode(credential_digest("fictional-combined-verifier-é"));
            db.execute(
                "INSERT INTO oauth_authorization_codes VALUES (?1,'fixture-owner','fixture-client',
                  'https://fixture.invalid/callback?a=1',?2,'userio',20,NULL)",
                params![credential_digest("fictional-combined-code").as_slice(), challenge],
            ).unwrap();
            db.execute(
                "INSERT INTO api_tokens VALUES ('fixture-refresh-id','fixture-owner',?1,
                  'oauth','refresh',NULL,20,'fixture-client','userio')",
                params![credential_digest("fictional-combined-refresh").as_slice()],
            ).unwrap();
        }
        db.pragma_update(None, "query_only", true).unwrap();
        Self { db }
    }

    pub(crate) fn authenticate(
        &self,
        id: &str,
        secret: Option<&str>,
    ) -> Result<VerifiedFixtureClient<'_>, ClientReadRefusal> {
        use ClientReadRefusal::*;
        // Actual registered ID selection, not an asserted client identity.
        // created_at is NOT an expiry. Code/refresh expiry remains in their
        // existing independent plan; the client row has no expiry field.
        let mut stmt = self.db.prepare(
            "SELECT id,secret_hash,redirect_uris,token_endpoint_auth_method
             FROM main.oauth_clients WHERE id=?1 COLLATE BINARY",
        ).map_err(|_| Unavailable)?;
        let mut rows = stmt.query(params![id]).map_err(|_| Unavailable)?;
        let Some(row) = rows.next().map_err(|_| Unavailable)? else {
            return Err(InvalidClient);
        };
        let row_id: String = row.get(0).map_err(|_| Unavailable)?;
        let digest: Option<Vec<u8>> = row.get(1).map_err(|_| Unavailable)?;
        let redirects: String = row.get(2).map_err(|_| Unavailable)?;
        let method: String = row.get(3).map_err(|_| Unavailable)?;
        if rows.next().map_err(|_| Unavailable)?.is_some() || row_id != id || row_id.is_empty() {
            return Err(Unavailable);
        }
        let method = match method.as_str() {
            "none" => ClientMethod::PublicNone,
            "client_secret_basic" => ClientMethod::ConfidentialBasic,
            "client_secret_post" => ClientMethod::ConfidentialPost,
            // Legacy treats unrecognized stored methods as confidential;
            // malformed metadata must not become an authenticated client.
            _ => return Err(Unavailable),
        };
        let secret = secret.filter(|s| !s.is_empty());
        if method == ClientMethod::PublicNone {
            if secret.is_some() {
                return Err(InvalidClient);
            }
            // Valid legacy public registration has no secret hash.
            if digest.is_some() {
                return Err(Unavailable);
            }
        } else {
            let secret = secret.ok_or(InvalidClient)?;
            let digest = digest.as_deref().ok_or(Unavailable)?;
            let computed = credential_digest(secret);
            if !bool::from(digest.ct_eq(computed.as_slice())) {
                return Err(InvalidClient);
            }
        }
        let registered_redirects: Vec<String> = serde_json::from_str(&redirects).map_err(|_| Unavailable)?;
        let mut seen = BTreeSet::new();
        if registered_redirects.is_empty() || registered_redirects.iter().any(|r| r.is_empty() || !seen.insert(r)) {
            return Err(Unavailable);
        }
        // Preserve exact raw strings. URI syntactic registration validation
        // remains a separate reviewed contract, never canonicalize equality.
        Ok(VerifiedFixtureClient { store: self, id: row_id, method, registered_redirects })
    }
}

// Only compiled in the fixture module. The proof cannot be constructed by
// siblings; accessors expose exact selected metadata and its owned read store.
impl VerifiedFixtureClient<'_> {
    pub(crate) fn id(&self) -> &str { &self.id }
    pub(crate) fn method(&self) -> ClientMethod { self.method }
    pub(crate) fn registered_redirects(&self) -> &[String] { &self.registered_redirects }
    pub(crate) fn read_connection(&self) -> &Connection {
        assert!(self.store.db.pragma_query_value(None, "query_only", |row| row.get::<_, bool>(0)).unwrap());
        &self.store.db
    }
}

#[test]
fn actual_legacy_client_read_selection_and_proof_fixtures() {
    let rows: Value = serde_json::from_str(include_str!(
        "../tests/fixtures/oauth_client_read.json"
    )).unwrap();
    for case in rows.as_array().unwrap() {
        let db = FixtureClientDb::new(case);
        assert!(db.db.pragma_query_value(None, "query_only", |row| row.get::<_, bool>(0)).unwrap());
        let basic = case["basic"].as_array().map(|pair| (
            pair[0].as_str().unwrap(), pair[1].as_str().unwrap()
        ));
        let selected = select_credentials(case["form_id"].as_str().unwrap(), case["form_secret"].as_str(), basic);
        let result = selected.and_then(|(id, secret)| db.authenticate(id, secret));
        let observed = match result {
            Ok(client) => {
                assert!(std::ptr::eq(client.store, &db));
                assert_eq!(client.id, "fixture-client");
                assert_eq!(client.method.name(), case["method"].as_str().unwrap());
                assert_eq!(client.registered_redirects, [
                    "https://fixture.invalid/callback?a=1",
                    "https://fixture.invalid/callback",
                ]);
                "verified_metadata"
            }
            Err(ClientReadRefusal::InvalidClient) => "invalid_client",
            Err(ClientReadRefusal::Unavailable) => "unavailable",
        };
        assert_eq!(observed, case["expected"].as_str().unwrap(), "{}", case["name"]);
    }
}
