//! Exact legacy immutable task trigger definitions only.
//! No request admission, grant, claim, identity resolution or row operation.
//! Caller-owned isolated fictional transaction, no database opening.
use super::{
    endpoint_shape, endpoint_table, existing_checked, require_isolated, require_prior,
    EndpointShape, TaskMandateOperationsBaseError, OBJECTS,
};
use rusqlite::Connection;
use rusqlite::Transaction;

struct Trigger {
    name: &'static str,
    table: &'static str,
    ddl: &'static str,
}

const TRIGGERS: &[Trigger] = &[
    Trigger {
        name: "task_mandates_immutable_update",
        table: "task_mandates",
        ddl: r#"CREATE TRIGGER IF NOT EXISTS main.task_mandates_immutable_update
            BEFORE UPDATE ON task_mandates
            WHEN NEW.user_id IS NOT OLD.user_id OR NEW.id IS NOT OLD.id
              OR NEW.issuer_user_id IS NOT OLD.issuer_user_id
              OR NEW.task_id IS NOT OLD.task_id OR NEW.actor_id IS NOT OLD.actor_id
              OR NEW.account_ref IS NOT OLD.account_ref OR NEW.channel IS NOT OLD.channel
              OR NEW.recipient_ids_json IS NOT OLD.recipient_ids_json
              OR NEW.purpose IS NOT OLD.purpose OR NEW.max_sends IS NOT OLD.max_sends
              OR NEW.policy_hash IS NOT OLD.policy_hash OR NEW.created_at IS NOT OLD.created_at
              OR NEW.expires_at IS NOT OLD.expires_at
              OR NOT ((NEW.revoked_at IS OLD.revoked_at AND NEW.version=OLD.version)
                      OR (OLD.revoked_at IS NULL AND NEW.revoked_at IS NOT NULL
                          AND NEW.version=OLD.version+1))
            BEGIN SELECT RAISE(ABORT,'task mandate policy is immutable'); END"#,
    },
    Trigger {
        name: "task_mandates_no_delete",
        table: "task_mandates",
        ddl: r#"CREATE TRIGGER IF NOT EXISTS main.task_mandates_no_delete
            BEFORE DELETE ON task_mandates
            BEGIN SELECT RAISE(ABORT,'task mandates are durable'); END"#,
    },
    Trigger {
        name: "task_mandate_operations_no_update",
        table: "task_mandate_operations",
        ddl: r#"CREATE TRIGGER IF NOT EXISTS main.task_mandate_operations_no_update
            BEFORE UPDATE ON task_mandate_operations
            BEGIN SELECT RAISE(ABORT,'task mandate reservations are immutable'); END"#,
    },
    Trigger {
        name: "task_mandate_operations_no_delete",
        table: "task_mandate_operations",
        ddl: r#"CREATE TRIGGER IF NOT EXISTS main.task_mandate_operations_no_delete
            BEFORE DELETE ON task_mandate_operations
            BEGIN SELECT RAISE(ABORT,'task mandate reservations are durable'); END"#,
    },
    Trigger {
        name: "task_contact_identity_bindings_no_update",
        table: "task_contact_identity_bindings",
        ddl: r#"CREATE TRIGGER IF NOT EXISTS main.task_contact_identity_bindings_no_update
                BEFORE UPDATE ON task_contact_identity_bindings
                BEGIN SELECT RAISE(ABORT,'task contact identity bindings are immutable'); END"#,
    },
    Trigger {
        name: "task_contact_identity_bindings_no_delete",
        table: "task_contact_identity_bindings",
        ddl: r#"CREATE TRIGGER IF NOT EXISTS main.task_contact_identity_bindings_no_delete
                BEFORE DELETE ON task_contact_identity_bindings
                BEGIN SELECT RAISE(ABORT,'task contact identity bindings are durable'); END"#,
    },
    Trigger {
        name: "task_contact_qualifications_no_update",
        table: "task_contact_qualifications",
        ddl: r#"CREATE TRIGGER IF NOT EXISTS main.task_contact_qualifications_no_update
                BEFORE UPDATE ON task_contact_qualifications
                BEGIN SELECT RAISE(ABORT,'task contact qualifications are immutable'); END"#,
    },
    Trigger {
        name: "task_contact_qualifications_no_delete",
        table: "task_contact_qualifications",
        ddl: r#"CREATE TRIGGER IF NOT EXISTS main.task_contact_qualifications_no_delete
                BEFORE DELETE ON task_contact_qualifications
                BEGIN SELECT RAISE(ABORT,'task contact qualifications are durable'); END"#,
    },
    Trigger {
        name: "task_mandate_qualifications_no_update",
        table: "task_mandate_qualifications",
        ddl: r#"CREATE TRIGGER IF NOT EXISTS main.task_mandate_qualifications_no_update
                BEFORE UPDATE ON task_mandate_qualifications
                BEGIN SELECT RAISE(ABORT,'task mandate qualification bindings are immutable'); END"#,
    },
    Trigger {
        name: "task_mandate_qualifications_no_delete",
        table: "task_mandate_qualifications",
        ddl: r#"CREATE TRIGGER IF NOT EXISTS main.task_mandate_qualifications_no_delete
                BEFORE DELETE ON task_mandate_qualifications
                BEGIN SELECT RAISE(ABORT,'task mandate qualification bindings are durable'); END"#,
    },
    Trigger {
        name: "task_mandate_draft_claims_no_update",
        table: "task_mandate_draft_claims",
        ddl: r#"CREATE TRIGGER IF NOT EXISTS main.task_mandate_draft_claims_no_update
                BEFORE UPDATE ON task_mandate_draft_claims
                BEGIN SELECT RAISE(ABORT,'task mandate draft bindings are immutable'); END"#,
    },
    Trigger {
        name: "task_mandate_draft_claims_no_delete",
        table: "task_mandate_draft_claims",
        ddl: r#"CREATE TRIGGER IF NOT EXISTS main.task_mandate_draft_claims_no_delete
                BEFORE DELETE ON task_mandate_draft_claims
                BEGIN SELECT RAISE(ABORT,'task mandate draft bindings are durable'); END"#,
    },
];

fn require_exact_tables(db: &Connection) -> Result<(), TaskMandateOperationsBaseError> {
    require_prior(db)?;
    for object in OBJECTS {
        if !existing_checked(db, object)? {
            return Err(TaskMandateOperationsBaseError::IncompatibleObject(
                object.name,
            ));
        }
        if endpoint_table(object.name)
            && !matches!(
                endpoint_shape(db, object)?,
                Some(EndpointShape::CurrentRequired | EndpointShape::LegacyAddedEmptyDefault)
            )
        {
            return Err(TaskMandateOperationsBaseError::IncompatibleObject(
                object.name,
            ));
        }
    }
    Ok(())
}

// Preserve every SQL token and quoted error-message literal. Ignore only
// whitespace between tokens, never the contents of a literal.
fn trigger_tokens(sql: &str) -> Vec<String> {
    let mut chars = sql.chars().peekable();
    let mut result = Vec::new();
    while let Some(ch) = chars.next() {
        if ch.is_ascii_whitespace() {
            continue;
        }
        let mut token = String::from(ch);
        if ch == '\'' {
            while let Some(next) = chars.next() {
                token.push(next);
                if next == '\'' {
                    break;
                }
            }
        } else if ch.is_ascii_alphanumeric() || ch == '_' {
            while chars
                .peek()
                .is_some_and(|next| next.is_ascii_alphanumeric() || *next == '_')
            {
                token.push(chars.next().expect("peeked character"));
            }
        }
        result.push(token);
    }
    if result.last().is_some_and(|token| token == ";") {
        result.pop();
    }
    result
}

fn trigger_exists(
    db: &Connection,
    trigger: &Trigger,
) -> Result<bool, TaskMandateOperationsBaseError> {
    let refuse = || TaskMandateOperationsBaseError::IncompatibleObject(trigger.name);
    let mut statement = db.prepare(
        "SELECT name,type,tbl_name,sql FROM main.sqlite_schema WHERE name=?1 COLLATE NOCASE",
    )?;
    let mut rows = statement.query([trigger.name])?;
    let Some(row) = rows.next()? else {
        return Ok(false);
    };
    let (name, kind, table, sql): (String, String, String, Option<String>) =
        (row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?);
    let Some(sql) = sql else {
        return Err(refuse());
    };
    let canonical = trigger.ddl.replacen("IF NOT EXISTS main.", "", 1);
    if name != trigger.name
        || kind != "trigger"
        || table != trigger.table
        || trigger_tokens(&sql) != trigger_tokens(&canonical)
        || rows.next()?.is_some()
    {
        return Err(refuse());
    }
    Ok(true)
}

/// Install only the exact existing legacy immutable protection declarations.
/// All present named definitions and prior table metadata are preflighted.
/// No trigger is dropped/replaced and caller retains outer rollback.
pub(crate) fn stage_task_immutable_triggers(
    tx: &mut Transaction<'_>,
) -> Result<usize, TaskMandateOperationsBaseError> {
    require_isolated(tx)?;
    require_exact_tables(tx)?;
    let present = TRIGGERS
        .iter()
        .map(|trigger| trigger_exists(tx, trigger))
        .collect::<Result<Vec<_>, _>>()?;
    let phase = tx.savepoint()?;
    let mut created = 0;
    for (trigger, exists) in TRIGGERS.iter().zip(present) {
        if !exists {
            phase.execute_batch(trigger.ddl)?;
            created += 1;
        }
    }
    for trigger in TRIGGERS {
        if !trigger_exists(&phase, trigger)? {
            return Err(TaskMandateOperationsBaseError::IncompatibleObject(
                trigger.name,
            ));
        }
    }
    phase.commit()?;
    Ok(created)
}

#[cfg(test)]
#[path = "task_immutable_trigger_schema_tests.rs"]
mod tests;
