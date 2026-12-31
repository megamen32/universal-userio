//! Exact empty identity-binding, qualification and mandate draft-claim
//! schema block only. No identity matching, qualification, grant, claim,
//! credentials, catalogue or other row/effect. Caller-owned fictional tx.
use super::{
    compatible_exists, require_isolated, tokens, Object, TaskMandateOperationsBaseError,
    OBJECTS as PRIOR_OBJECTS,
};
use rusqlite::{Connection, OptionalExtension, Transaction};

const OBJECTS: &[Object] = &[
    Object {
        name: "task_contact_identity_bindings",
        kind: "table",
        table: "task_contact_identity_bindings",
        ddl: r#"CREATE TABLE IF NOT EXISTS main.task_contact_identity_bindings (
                user_id TEXT NOT NULL,id TEXT NOT NULL,task_id TEXT NOT NULL,
                actor_id TEXT NOT NULL,project_id TEXT NOT NULL,
                catalog_namespace TEXT NOT NULL,catalog_record_id TEXT NOT NULL,
                catalog_contact_id TEXT NOT NULL,provider TEXT NOT NULL,
                account_ref TEXT NOT NULL,peer_id TEXT NOT NULL,peer_kind TEXT NOT NULL,
                endpoint_id TEXT NOT NULL,conversation_id TEXT NOT NULL,
                identity_hash TEXT NOT NULL,created_at REAL NOT NULL,
                PRIMARY KEY(user_id,id),
                UNIQUE(user_id,task_id,actor_id,catalog_namespace,catalog_record_id,
                       catalog_contact_id,account_ref,provider)
            );"#,
    },
    Object {
        name: "task_contact_qualifications",
        kind: "table",
        table: "task_contact_qualifications",
        ddl: r#"CREATE TABLE IF NOT EXISTS main.task_contact_qualifications (
                user_id TEXT NOT NULL,id TEXT NOT NULL,task_id TEXT NOT NULL,
                actor_id TEXT NOT NULL,project_id TEXT NOT NULL,
                catalog_namespace TEXT NOT NULL,catalog_record_id TEXT NOT NULL,
                catalog_contact_id TEXT NOT NULL,catalog_revision TEXT NOT NULL,
                contact_version TEXT NOT NULL,provider TEXT NOT NULL,
                account_ref TEXT NOT NULL,peer_id TEXT NOT NULL,peer_kind TEXT NOT NULL,
                endpoint_id TEXT NOT NULL,conversation_id TEXT NOT NULL,
                identity_binding_id TEXT NOT NULL,
                binding_hash TEXT NOT NULL,
                expires_at REAL NOT NULL,created_at REAL NOT NULL,
                PRIMARY KEY(user_id,id),
                UNIQUE(user_id,task_id,actor_id,catalog_namespace,catalog_record_id,
                       catalog_contact_id,catalog_revision,account_ref,provider,peer_id),
                FOREIGN KEY(user_id,identity_binding_id)
                    REFERENCES task_contact_identity_bindings(user_id,id)
            );"#,
    },
    Object {
        name: "task_contact_qualification_identity_idx",
        kind: "index",
        table: "task_contact_qualifications",
        ddl: r#"CREATE INDEX IF NOT EXISTS main.task_contact_qualification_identity_idx
                ON task_contact_qualifications(user_id,account_ref,provider,peer_id);"#,
    },
    Object {
        name: "task_mandate_qualifications",
        kind: "table",
        table: "task_mandate_qualifications",
        ddl: r#"CREATE TABLE IF NOT EXISTS main.task_mandate_qualifications (
                user_id TEXT NOT NULL,mandate_id TEXT NOT NULL,
                qualification_id TEXT NOT NULL,task_id TEXT NOT NULL,
                actor_id TEXT NOT NULL,account_ref TEXT NOT NULL,provider TEXT NOT NULL,
                peer_id TEXT NOT NULL,binding_hash TEXT NOT NULL,
                PRIMARY KEY(user_id,mandate_id,qualification_id),
                UNIQUE(user_id,mandate_id,account_ref,provider,peer_id),
                FOREIGN KEY(user_id,mandate_id) REFERENCES task_mandates(user_id,id),
                FOREIGN KEY(user_id,qualification_id)
                    REFERENCES task_contact_qualifications(user_id,id)
            );"#,
    },
    Object {
        name: "task_mandate_draft_claims",
        kind: "table",
        table: "task_mandate_draft_claims",
        ddl: r#"CREATE TABLE IF NOT EXISTS main.task_mandate_draft_claims (
                user_id TEXT NOT NULL,draft_id TEXT NOT NULL,mandate_id TEXT NOT NULL,
                operation_id TEXT NOT NULL,qualification_id TEXT NOT NULL,
                operation_hash TEXT NOT NULL,binding_hash TEXT NOT NULL,created_at REAL NOT NULL,
                PRIMARY KEY(user_id,draft_id),
                UNIQUE(user_id,mandate_id,operation_id),
                FOREIGN KEY(user_id,mandate_id,operation_id)
                    REFERENCES task_mandate_operations(user_id,mandate_id,operation_id),
                FOREIGN KEY(user_id,qualification_id)
                    REFERENCES task_contact_qualifications(user_id,id)
            );"#,
    },
    Object {
        name: "task_mandate_draft_claim_operation_idx",
        kind: "index",
        table: "task_mandate_draft_claims",
        ddl: r#"CREATE INDEX IF NOT EXISTS main.task_mandate_draft_claim_operation_idx
                ON task_mandate_draft_claims(user_id,mandate_id,operation_id);"#,
    },
];

type ForeignKey = (i64, i64, &'static str, &'static str, &'static str);

fn expected_foreign_keys(name: &str) -> &'static [ForeignKey] {
    match name {
        "task_contact_identity_bindings" => &[],
        "task_contact_qualifications" => &[
            (0, 0, "task_contact_identity_bindings", "user_id", "user_id"),
            (
                0,
                1,
                "task_contact_identity_bindings",
                "identity_binding_id",
                "id",
            ),
        ],
        "task_mandate_qualifications" => &[
            (0, 0, "task_contact_qualifications", "user_id", "user_id"),
            (
                0,
                1,
                "task_contact_qualifications",
                "qualification_id",
                "id",
            ),
            (1, 0, "task_mandates", "user_id", "user_id"),
            (1, 1, "task_mandates", "mandate_id", "id"),
        ],
        "task_mandate_draft_claims" => &[
            (0, 0, "task_contact_qualifications", "user_id", "user_id"),
            (
                0,
                1,
                "task_contact_qualifications",
                "qualification_id",
                "id",
            ),
            (1, 0, "task_mandate_operations", "user_id", "user_id"),
            (1, 1, "task_mandate_operations", "mandate_id", "mandate_id"),
            (
                1,
                2,
                "task_mandate_operations",
                "operation_id",
                "operation_id",
            ),
        ],
        _ => &[],
    }
}

fn exact_foreign_keys(db: &Connection, name: &str) -> rusqlite::Result<bool> {
    let mut statement = db.prepare(
        r#"SELECT id,seq,"table","from","to",on_update,on_delete,"match"
       FROM pragma_foreign_key_list(?1,'main') ORDER BY id,seq"#,
    )?;
    let mut rows = statement.query([name])?;
    for (id, seq, target, from, to) in expected_foreign_keys(name) {
        let Some(row) = rows.next()? else {
            return Ok(false);
        };
        if row.get::<_, i64>(0)? != *id
            || row.get::<_, i64>(1)? != *seq
            || row.get::<_, String>(2)? != *target
            || row.get::<_, String>(3)? != *from
            || row.get::<_, String>(4)? != *to
            || row.get::<_, String>(5)? != "NO ACTION"
            || row.get::<_, String>(6)? != "NO ACTION"
            || row.get::<_, String>(7)? != "NONE"
        {
            return Ok(false);
        }
    }
    Ok(rows.next()?.is_none())
}

fn require_prior(db: &Connection) -> Result<(), TaskMandateOperationsBaseError> {
    for object in PRIOR_OBJECTS {
        if !compatible_exists(db, object)? {
            return Err(TaskMandateOperationsBaseError::IncompatibleObject(
                object.name,
            ));
        }
    }
    Ok(())
}

fn existing_checked(
    db: &Connection,
    object: &Object,
) -> Result<bool, TaskMandateOperationsBaseError> {
    let present = if endpoint_table(object.name) {
        endpoint_shape(db, object)?.is_some()
    } else {
        compatible_exists(db, object)?
    };
    if present && object.kind == "table" && !exact_foreign_keys(db, object.name)? {
        return Err(TaskMandateOperationsBaseError::IncompatibleObject(
            object.name,
        ));
    }
    Ok(present)
}

/// The existing exact legacy mandate and qualification shapes, observed on
/// the caller's retained read-only snapshot. No CREATE or read of task rows.
pub(crate) fn validate_task_reply_scope_read_snapshot(
    db: &Connection,
) -> Result<(), TaskMandateOperationsBaseError> {
    require_prior(db)?;
    for object in PRIOR_OBJECTS.iter().chain(OBJECTS) {
        let shadow: bool = db.query_row(
            "SELECT EXISTS(SELECT 1 FROM temp.sqlite_schema WHERE name=?1 COLLATE NOCASE)",
            [object.name],
            |r| r.get(0),
        )?;
        if shadow {
            return Err(TaskMandateOperationsBaseError::IncompatibleObject(
                object.name,
            ));
        }
    }
    for object in OBJECTS {
        if !existing_checked(db, object)? {
            return Err(TaskMandateOperationsBaseError::IncompatibleObject(
                object.name,
            ));
        }
    }
    Ok(())
}

/// Six adjacent exact legacy CREATE statements after the preceding mandate
/// and operation structures. All existing metadata preflighted; one nested
/// savepoint, never commits the caller transaction.
pub(crate) fn stage_task_mandate_qualification_claims_base(
    tx: &mut Transaction<'_>,
) -> Result<usize, TaskMandateOperationsBaseError> {
    require_isolated(tx)?;
    require_prior(tx)?;
    let present = OBJECTS
        .iter()
        .map(|object| existing_checked(tx, object))
        .collect::<Result<Vec<_>, _>>()?;
    let phase = tx.savepoint()?;
    let mut created = 0;
    for (object, exists) in OBJECTS.iter().zip(present) {
        if !exists {
            phase.execute_batch(object.ddl)?;
            created += 1;
        }
    }
    for object in OBJECTS {
        if !existing_checked(&phase, object)? {
            return Err(TaskMandateOperationsBaseError::IncompatibleObject(
                object.name,
            ));
        }
    }
    phase.commit()?;
    Ok(created)
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum EndpointShape {
    LegacyAbsent,
    CurrentRequired,
    LegacyAddedEmptyDefault,
}

fn endpoint_table(name: &str) -> bool {
    matches!(
        name,
        "task_contact_identity_bindings" | "task_contact_qualifications"
    )
}

// The exact current declaration requires a value with no SQL default.
// The known earlier declaration omitted endpoint_id; the fixed legacy
// metadata addition appends it before the constraints with default ''.
// Preserve each exact shape; absent/empty never establishes identity.
fn endpoint_shape(
    db: &Connection,
    object: &Object,
) -> Result<Option<EndpointShape>, TaskMandateOperationsBaseError> {
    let refuse = || TaskMandateOperationsBaseError::IncompatibleObject(object.name);
    let stored: Option<(String, String, String, Option<String>)> = db
        .query_row(
            "SELECT name,type,tbl_name,sql FROM main.sqlite_schema WHERE name=?1 COLLATE NOCASE",
            [object.name],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .optional()?;
    let Some((name, kind, table, sql)) = stored else {
        return Ok(None);
    };
    let Some(sql) = sql else {
        return Err(refuse());
    };
    if name != object.name || kind != "table" || table != object.table {
        return Err(refuse());
    }
    let current = object.ddl.replacen("IF NOT EXISTS main.", "", 1);
    let old = current.replacen("endpoint_id TEXT NOT NULL,", "", 1);
    let migrated = old.replacen(
        "created_at REAL NOT NULL,",
        "created_at REAL NOT NULL, endpoint_id TEXT NOT NULL DEFAULT '',",
        1,
    );
    if old == current || migrated == old {
        return Err(refuse());
    }
    let actual = tokens(&sql);
    let shape = if actual == tokens(&current) {
        EndpointShape::CurrentRequired
    } else if actual == tokens(&old) {
        EndpointShape::LegacyAbsent
    } else if actual == tokens(&migrated) {
        EndpointShape::LegacyAddedEmptyDefault
    } else {
        return Err(refuse());
    };
    let ordinary: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM pragma_table_list(?1)
        WHERE schema='main' AND name=?1 COLLATE BINARY AND type='table' AND wr=0 AND strict=0)",
        [object.name],
        |r| r.get(0),
    )?;
    if !ordinary {
        return Err(refuse());
    }
    // Check the actual default literal independently. Whitespace within a
    // quoted SQL default is significant and must not be accepted as empty.
    let facts: Option<(String, String, i64, Option<String>, i64, i64)> = db
        .query_row(
            r#"SELECT name,type,"notnull",dflt_value,pk,hidden
          FROM pragma_table_xinfo(?1,'main') WHERE name='endpoint_id' COLLATE NOCASE"#,
            [object.name],
            |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                ))
            },
        )
        .optional()?;
    match (shape, facts) {
        (EndpointShape::LegacyAbsent, None) => Ok(Some(shape)),
        (EndpointShape::CurrentRequired, Some((name, kind, 1, None, 0, 0)))
            if name == "endpoint_id" && kind == "TEXT" =>
        {
            Ok(Some(shape))
        }
        (EndpointShape::LegacyAddedEmptyDefault, Some((name, kind, 1, Some(default), 0, 0)))
            if name == "endpoint_id" && kind == "TEXT" && default == "''" =>
        {
            Ok(Some(shape))
        }
        _ => Err(refuse()),
    }
}

// Separate fixed endpoint metadata stage; no backfill or authorization.
#[path = "task_endpoint_metadata_additive.rs"]
mod endpoint_metadata_additive;
pub(crate) use endpoint_metadata_additive::stage_task_endpoint_metadata;

#[cfg(test)]
#[path = "task_mandate_qualification_claims_base_schema_tests.rs"]
mod tests;

// Separate exact immutable trigger declaration phase, no row operation.
#[path = "task_immutable_trigger_schema.rs"]
mod immutable_triggers;
pub(crate) use immutable_triggers::stage_task_immutable_triggers;
