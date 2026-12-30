//! Test-only fixture for exact GET /v1/connection-principal self metadata.
//! The existing outer authority must already resolve and admit the same
//! principal. The flag can_manage is legacy UI display only, not a grant.
//! No route activation, headers/credentials parsing, provider or real DB.
//! A missing or inconsistent stored current identity is unavailable rather
//! than inferring a favorable display default for an orphaned fact.

use super::project_capability_status;
use crate::AdmittedOwner;
use rusqlite::{params, Connection};
use serde_json::{json, Value};

struct VerifiedSelf<'a> {
    owner: AdmittedOwner<'a>,
    username: &'a str,
    service_account: bool,
    read_only: bool,
}
#[derive(Debug, PartialEq, Eq)]
enum DiagnosticReply {
    Unavailable,
    Http {
        status: u16,
        body: Value,
        cache_control: Option<&'static str>,
    },
}

struct Fixture {
    connection: Connection,
}
enum Scenario<'a> {
    Preference(Option<&'a str>),
    MalformedPreference,
    MissingOwner,
    ChangedUsername,
    SchemaUnavailable,
}
impl Fixture {
    fn new(scenario: Scenario<'_>) -> rusqlite::Result<Self> {
        let connection = Connection::open_in_memory()?;
        connection.execute_batch(
            "CREATE TABLE users (id TEXT PRIMARY KEY, username TEXT NOT NULL);
             CREATE TABLE user_preferences (user_id TEXT NOT NULL,key TEXT NOT NULL,
                value TEXT NOT NULL,updated_at REAL NOT NULL,PRIMARY KEY(user_id,key));
             INSERT INTO users VALUES ('fictional-self','fictional-name'),('fictional-other','other-name');
             INSERT INTO user_preferences VALUES ('fictional-other','capability:read','off',0),
                ('fictional-self','send_enabled','off',0);",
        )?;
        match scenario {
            Scenario::Preference(Some(value)) => {
                connection.execute(
                    "INSERT INTO user_preferences VALUES ('fictional-self','capability:read',?,0)",
                    params![value],
                )?;
            }
            Scenario::Preference(None) => {}
            Scenario::MalformedPreference => connection.execute_batch(
                "INSERT INTO user_preferences VALUES ('fictional-self','capability:read',x'ff',0);",
            )?,
            Scenario::MissingOwner => {
                connection.execute_batch("DELETE FROM users WHERE id='fictional-self';")?
            }
            Scenario::ChangedUsername => connection
                .execute_batch("UPDATE users SET username='changed' WHERE id='fictional-self';")?,
            Scenario::SchemaUnavailable => {
                connection.execute_batch("DROP TABLE user_preferences;")?
            }
        }
        connection.execute_batch("PRAGMA query_only=ON;")?;
        Ok(Self { connection })
    }

    fn observe(&self, verified: Option<&VerifiedSelf<'_>>) -> DiagnosticReply {
        let Some(verified) = verified else {
            return DiagnosticReply::Unavailable;
        };
        // This path is not a read-only-token allowlisted GET. Preserve the
        // earlier legacy guard, before even accessing the preference store.
        if verified.read_only {
            return DiagnosticReply::Http {
                status: 403,
                body: json!({"error":"read_only_token"}),
                cache_control: None,
            };
        }
        let can_manage = if verified.service_account {
            // Exact legacy short circuit: no preference lookup for service
            // metadata. Other outer scope restrictions remain external.
            false
        } else {
            match self.owner_read_status(verified) {
                Ok(Some(value)) => value,
                _ => return DiagnosticReply::Unavailable,
            }
        };
        DiagnosticReply::Http {
            status: 200,
            body: json!({
                "user_id": verified.owner.user_id(),
                "username": verified.username,
                "can_manage": can_manage
            }),
            cache_control: Some("no-store"),
        }
    }

    fn owner_read_status(&self, verified: &VerifiedSelf<'_>) -> rusqlite::Result<Option<bool>> {
        let query_only: bool = self
            .connection
            .query_row("PRAGMA query_only", [], |row| row.get(0))?;
        if !query_only || verified.username.is_empty() {
            return Ok(None);
        }
        // Check the exact current stored identity, not a username alias or
        // default user. The reported username is still the verified one.
        let mut users = self
            .connection
            .prepare("SELECT username FROM main.users WHERE id=? LIMIT 2")?;
        let mut rows = users.query(params![verified.owner.user_id()])?;
        let Some(row) = rows.next()? else {
            return Ok(None);
        };
        let username: String = row.get(0)?;
        if username != verified.username || rows.next()?.is_some() {
            return Ok(None);
        }
        let mut statement = self.connection.prepare(
            "SELECT value FROM main.user_preferences WHERE user_id=? AND key='capability:read' LIMIT 2",
        )?;
        let mut rows = statement.query(params![verified.owner.user_id()])?;
        let value = match rows.next()? {
            Some(row) => Some(row.get::<_, String>(0)?),
            None => None,
        };
        if rows.next()?.is_some() {
            return Ok(None);
        }
        // Exact legacy display preference, including intentional default
        // for missing row only. It never grants any operation.
        Ok(Some(project_capability_status(value.as_deref())))
    }
}

fn fictional_self(service_account: bool, read_only: bool) -> VerifiedSelf<'static> {
    VerifiedSelf {
        owner: AdmittedOwner::from_admission("fictional-self").unwrap(),
        username: "fictional-name",
        service_account,
        read_only,
    }
}
fn expected(can_manage: bool) -> DiagnosticReply {
    DiagnosticReply::Http {
        status: 200,
        body: json!({"user_id":"fictional-self","username":"fictional-name","can_manage":can_manage}),
        cache_control: Some("no-store"),
    }
}

#[test]
fn exact_owner_preference_and_envelope() {
    let verified = fictional_self(false, false);
    for (value, enabled) in [
        (None, true),
        (Some(""), true),
        (Some("1"), true),
        (Some("OFF"), false),
        (Some("\u{1c} false \u{1f}"), false),
        (Some("No"), false),
        (Some("0"), false),
    ] {
        let store = Fixture::new(Scenario::Preference(value)).unwrap();
        assert_eq!(store.observe(Some(&verified)), expected(enabled));
    }
}

#[test]
fn short_circuit_outer_readonly_gate_and_missing_facts() {
    let store = Fixture::new(Scenario::SchemaUnavailable).unwrap();
    assert_eq!(store.observe(None), DiagnosticReply::Unavailable);
    assert_eq!(
        store.observe(Some(&fictional_self(true, false))),
        expected(false)
    );
    assert_eq!(
        store.observe(Some(&fictional_self(false, true))),
        DiagnosticReply::Http {
            status: 403,
            body: json!({"error":"read_only_token"}),
            cache_control: None,
        }
    );
    for scenario in [
        Scenario::SchemaUnavailable,
        Scenario::MalformedPreference,
        Scenario::MissingOwner,
        Scenario::ChangedUsername,
    ] {
        let store = Fixture::new(scenario).unwrap();
        assert_eq!(
            store.observe(Some(&fictional_self(false, false))),
            DiagnosticReply::Unavailable
        );
    }
}
