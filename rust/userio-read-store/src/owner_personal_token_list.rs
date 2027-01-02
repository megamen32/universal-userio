//! Exact personal token history metadata from an already-admitted owner.
//! No token hash, credential value, new authorization or write path is read.
use crate::AdmittedOwner;
use rusqlite::Transaction;
use serde_json::{json, Value};

pub(crate) fn personal_token_list_in_snapshot(
    snapshot: &Transaction<'_>,
    owner: &AdmittedOwner<'_>,
) -> Result<Value, ()> {
    let mut statement = snapshot
        .prepare(include_str!("owner_personal_token_list.sql"))
        .map_err(|_| ())?;
    let rows = statement
        .query_map([owner.user_id()], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, f64>(2)?,
                row.get::<_, Option<f64>>(3)?,
                row.get::<_, Option<f64>>(4)?,
                row.get::<_, String>(5)?,
                row.get::<_, Option<String>>(6)?,
            ))
        })
        .map_err(|_| ())?;
    let mut tokens = Vec::new();
    for row in rows {
        let (id, name, created_at, revoked_at, expires_at, scope, refs) = row.map_err(|_| ())?;
        let (grants, account_refs) = match scope.as_str() {
            "scoped_messenger" | "messenger_actions" | "telegram_admin" => {
                let value = serde_json::from_str::<Value>(
                    refs.as_deref().filter(|value| !value.is_empty()).unwrap_or("[]"),
                )
                .map_err(|_| ())?;
                if scope == "scoped_messenger" {
                    (value, Value::Null)
                } else {
                    (Value::Null, value)
                }
            }
            _ => (Value::Null, Value::Null),
        };
        tokens.push(json!({
            "id": id, "name": name, "created_at": created_at,
            "revoked_at": revoked_at, "expires_at": expires_at,
            "scope": scope, "grants": grants, "account_refs": account_refs,
        }));
    }
    Ok(json!({"tokens": tokens}))
}
