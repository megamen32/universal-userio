//! Existing configured owner only, no bootstrap creation, credential access,
//! setting repair or grant. Fixed legacy row conversion in the same retained
//! staged constructor transaction; every copy must read back before source drop.
use crate::{
    auth_base_schema::validate_existing_owner_catalogue,
    configured_owner_principal::earliest_owner_bootstrap_observation::EARLIEST_CONFIGURED_QUERY,
};
use rusqlite::{OptionalExtension, Transaction};
use std::collections::BTreeSet;

#[derive(Debug)]
pub(crate) enum OwnerLegacyEffectError {
    Storage(rusqlite::Error),
    Owner,
    UnsafeLegacy,
    CopyMismatch,
}
impl From<rusqlite::Error> for OwnerLegacyEffectError {
    fn from(error: rusqlite::Error) -> Self {
        Self::Storage(error)
    }
}
#[derive(Debug, PartialEq, Eq)]
pub(super) struct ExistingOwnerBootstrap {
    id: String,
    username: String,
    created_at_bits: u64,
}
pub(super) fn stage_existing_owner_bootstrap(
    tx: &Transaction<'_>,
    expected_owner_id: &str,
) -> Result<ExistingOwnerBootstrap, OwnerLegacyEffectError> {
    use OwnerLegacyEffectError::Owner;
    validate_existing_owner_catalogue(tx).map_err(|_| Owner)?;
    let mut statement = tx.prepare(EARLIEST_CONFIGURED_QUERY)?;
    let mut rows = statement.query([])?;
    let row = rows.next()?.ok_or(Owner)?;
    let requested: Option<String> = row.get(0)?;
    let id: Option<String> = row.get(1)?;
    let username: Option<String> = row.get(2)?;
    let role: Option<String> = row.get(3)?;
    let earliest: Option<String> = row.get(4)?;
    let created: Option<f64> = row.get(5)?;
    let ties: i64 = row.get(6)?;
    if rows.next()?.is_some() {
        return Err(Owner);
    }
    let (Some(requested), Some(id), Some(username), Some(role), Some(earliest), Some(created)) =
        (requested, id, username, role, earliest, created)
    else {
        return Err(Owner);
    };
    if requested != id
        || id != expected_owner_id
        || earliest != id
        || role != "owner"
        || ties != 1
        || !created.is_finite()
        || [&id, &username, &earliest]
            .iter()
            .any(|value| value.trim().is_empty() || value.chars().any(char::is_control))
    {
        return Err(Owner);
    }
    Ok(ExistingOwnerBootstrap {
        id,
        username,
        created_at_bits: created.to_bits(),
    })
}

struct Spec {
    table: &'static str,
    legacy: &'static str,
    columns: &'static [&'static str],
}
const SPECS: [Spec; 6] = [
    Spec {
        table: "conversations",
        legacy: "legacy_conversations",
        columns: &[
            "id",
            "conversation_key",
            "route_id",
            "source",
            "sender",
            "identity_id",
            "response_mode",
            "updated_at",
        ],
    },
    Spec {
        table: "messages",
        legacy: "legacy_messages",
        columns: &[
            "source",
            "message_id",
            "conversation_id",
            "sender",
            "body",
            "received_at",
            "seen_at",
        ],
    },
    Spec {
        table: "drafts",
        legacy: "legacy_drafts",
        columns: &[
            "id",
            "conversation_id",
            "body",
            "status",
            "created_at",
            "approved_at",
            "outbox_receipt",
        ],
    },
    Spec {
        table: "identities",
        legacy: "legacy_identities",
        columns: &["source", "external_id", "identity_id", "display_name"],
    },
    Spec {
        table: "reply_rules",
        legacy: "legacy_reply_rules",
        columns: &["identity_id", "source", "route_id", "response_mode"],
    },
    Spec {
        table: "provider_accounts",
        legacy: "legacy_provider_accounts",
        columns: &[
            "id",
            "provider",
            "display_name",
            "can_read",
            "can_reply",
            "credential_ref",
            "enabled",
        ],
    },
];
fn columns(
    tx: &Transaction<'_>,
    name: &str,
) -> Result<Option<BTreeSet<String>>, OwnerLegacyEffectError> {
    let object: Option<(String, String)> = tx
        .query_row(
            "SELECT name,type FROM main.sqlite_schema WHERE name=?1 COLLATE NOCASE",
            [name],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    let Some((actual, kind)) = object else {
        return Ok(None);
    };
    if actual != name || kind != "table" {
        return Err(OwnerLegacyEffectError::UnsafeLegacy);
    }
    let mut stmt = tx.prepare("SELECT name FROM pragma_table_info(?1,'main')")?;
    let rows = stmt.query_map([name], |r| r.get(0))?;
    Ok(Some(rows.collect::<Result<_, _>>()?))
}
fn require_no_fk_dependents(tx: &Transaction<'_>) -> Result<(), OwnerLegacyEffectError> {
    let mut tables = tx.prepare(
        "SELECT name FROM main.sqlite_schema WHERE type='table' AND name NOT GLOB 'sqlite_*'",
    )?;
    let names = tables.query_map([], |r| r.get::<_, String>(0))?;
    for name in names {
        let name = name?;
        let mut refs = tx.prepare(r#"SELECT "table" FROM pragma_foreign_key_list(?1,'main')"#)?;
        let refs = refs.query_map([&name], |r| r.get::<_, String>(0))?;
        for target in refs {
            let target = target?;
            if SPECS.iter().any(|s| {
                target.eq_ignore_ascii_case(s.table) || target.eq_ignore_ascii_case(s.legacy)
            }) {
                return Err(OwnerLegacyEffectError::UnsafeLegacy);
            }
        }
    }
    Ok(())
}
fn release_legacy_index_names(tx: &Transaction<'_>) -> Result<(), OwnerLegacyEffectError> {
    for (name, legacy) in [
        ("messages_conversation_idx", "legacy_messages"),
        ("messages_source_freshness_idx", "legacy_messages"),
        ("drafts_conversation_idx", "legacy_drafts"),
    ] {
        let actual: Option<(String, String, String)> = tx
            .query_row(
                "SELECT name,tbl_name,type FROM main.sqlite_schema WHERE name=?1 COLLATE NOCASE",
                [name],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?;
        if let Some((actual, table, kind)) = actual {
            if actual == name && table == legacy && kind == "index" {
                // The old table is dropped by the real legacy phase after
                // copy. Release only its fixed conflicting auxiliary name.
                tx.execute_batch(&format!(r#"DROP INDEX main."{name}""#))?;
            }
        }
    }
    Ok(())
}
pub(super) struct PreparedLegacyConversion {
    owner: ExistingOwnerBootstrap,
    sources: Vec<usize>,
    renamed: bool,
}
impl PreparedLegacyConversion {
    pub(super) fn renamed(&self) -> bool { self.renamed }
}
pub(super) fn prepare_legacy_conversion(
    tx: &Transaction<'_>,
    owner: ExistingOwnerBootstrap,
) -> Result<PreparedLegacyConversion, OwnerLegacyEffectError> {
    use OwnerLegacyEffectError::UnsafeLegacy;
    let conv = columns(tx, "conversations")?;
    let is_legacy = conv.as_ref().is_some_and(|c| !c.contains("user_id"))
        || columns(tx, "legacy_conversations")?.is_some();
    let mut sources = Vec::new();
    if !is_legacy {
        // Do not silently accept stranded old tables or unscoped tables
        // without the legacy constructor's discriminator.
        for spec in &SPECS {
            if columns(tx, spec.legacy)?.is_some()
                || columns(tx, spec.table)?.is_some_and(|c| !c.contains("user_id"))
            {
                return Err(UnsafeLegacy);
            }
        }
        return Ok(PreparedLegacyConversion { owner, sources, renamed: false });
    }
    require_no_fk_dependents(tx)?;
    // Validate all six source/destination shapes before any rename.
    let mut renames = Vec::new();
    for (i, spec) in SPECS.iter().enumerate() {
        let src = columns(tx, spec.legacy)?;
        let dst = columns(tx, spec.table)?;
        match (src, dst) {
            (Some(source), target) => {
                if source.contains("user_id")
                    || target.as_ref().is_some_and(|c| !c.contains("user_id"))
                {
                    return Err(UnsafeLegacy);
                }
                sources.push(i);
            }
            (None, Some(target)) if !target.contains("user_id") => {
                sources.push(i);
                renames.push(i);
            }
            (None, Some(_)) => {} // already owner-scoped; never reassign
            (None, None) => {}
        }
    }
    let renamed = !renames.is_empty();
    for i in renames {
        let spec = &SPECS[i];
        tx.execute_batch(&format!(
            r#"ALTER TABLE main."{}" RENAME TO "{}""#,
            spec.table, spec.legacy
        ))?;
    }
    release_legacy_index_names(tx)?;
    Ok(PreparedLegacyConversion { owner, sources, renamed })
}

fn copy_exact(
    tx: &Transaction<'_>,
    spec: &Spec,
    owner: &str,
) -> Result<(), OwnerLegacyEffectError> {
    use OwnerLegacyEffectError::{CopyMismatch, UnsafeLegacy};
    let available = columns(tx, spec.legacy)?.ok_or(UnsafeLegacy)?;
    let destination = columns(tx, spec.table)?.ok_or(UnsafeLegacy)?;
    if available.contains("user_id")
        || !destination.contains("user_id")
        || spec
            .columns
            .iter()
            .any(|column| !destination.contains(*column))
    {
        return Err(UnsafeLegacy);
    }
    let triggers:bool=tx.query_row("SELECT EXISTS(SELECT 1 FROM main.sqlite_schema WHERE type='trigger' AND tbl_name=?1 COLLATE NOCASE)",[spec.table],|r|r.get(0))?;
    if triggers {
        return Err(UnsafeLegacy);
    }
    let targets = spec.columns.join(",");
    let expressions = spec
        .columns
        .iter()
        .map(|column| {
            if available.contains(*column) {
                *column
            } else if *column == "response_mode" {
                "'approve'"
            } else {
                "NULL"
            }
        })
        .collect::<Vec<_>>()
        .join(",");
    let legacy = spec.legacy;
    let table = spec.table;
    let source_count: i64 =
        tx.query_row(&format!("SELECT COUNT(*) FROM main.{legacy}"), [], |r| {
            r.get(0)
        })?;
    let distinct: i64 = tx.query_row(
        &format!("SELECT COUNT(*) FROM (SELECT DISTINCT {expressions} FROM main.{legacy})"),
        [],
        |r| r.get(0),
    )?;
    if source_count != distinct {
        return Err(CopyMismatch);
    }
    let before: i64 = tx.query_row(&format!("SELECT COUNT(*) FROM main.{table}"), [], |r| {
        r.get(0)
    })?;
    let inserted=tx.execute(&format!("INSERT OR IGNORE INTO main.{table}(user_id,{targets}) SELECT ?1,{expressions} FROM main.{legacy}"),[owner])?;
    let after: i64 = tx.query_row(&format!("SELECT COUNT(*) FROM main.{table}"), [], |r| {
        r.get(0)
    })?;
    if after.checked_sub(before) != i64::try_from(inserted).ok() {
        return Err(CopyMismatch);
    }
    let differences:i64=tx.query_row(&format!("SELECT COUNT(*) FROM (SELECT ?1,{expressions} FROM main.{legacy} EXCEPT SELECT user_id,{targets} FROM main.{table} WHERE user_id=?1)"),[owner],|r|r.get(0))?;
    if differences != 0 {
        return Err(CopyMismatch);
    }
    Ok(())
}

/// Opaque actual completion from this same transaction; never public owner
/// admission or permission to commit the staged constructor.
pub(super) struct LegacyConversionCompletion {
    _owner: ExistingOwnerBootstrap,
}
impl LegacyConversionCompletion {
    pub(super) fn recheck_owner(&self, tx: &Transaction<'_>, expected_owner_id: &str) -> Result<(), OwnerLegacyEffectError> {
        if stage_existing_owner_bootstrap(tx, expected_owner_id)? != self._owner {
            return Err(OwnerLegacyEffectError::Owner);
        }
        Ok(())
    }
}
pub(super) fn finish_legacy_conversion(
    tx: &Transaction<'_>,
    prepared: PreparedLegacyConversion,
) -> Result<LegacyConversionCompletion, OwnerLegacyEffectError> {
    use OwnerLegacyEffectError::{CopyMismatch, Owner};
    let owner = &prepared.owner;
    if stage_existing_owner_bootstrap(tx, &owner.id)? != *owner {
        return Err(Owner);
    }
    for &i in &prepared.sources {
        copy_exact(tx, &SPECS[i], &owner.id)?;
    }
    for &i in &prepared.sources {
        let spec = &SPECS[i];
        tx.execute_batch(&format!(r#"DROP TABLE main."{}""#, spec.legacy))?;
        if columns(tx, spec.legacy)?.is_some() {
            return Err(CopyMismatch);
        }
    }
    if stage_existing_owner_bootstrap(tx, &owner.id)? != *owner {
        return Err(Owner);
    }
    Ok(LegacyConversionCompletion {
        _owner: prepared.owner,
    })
}
