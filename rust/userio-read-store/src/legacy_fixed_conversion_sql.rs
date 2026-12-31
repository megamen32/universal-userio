//! Fixed ordinary legacy conversion SQL builder. The retained read-only
//! owner observation and the existing OS writer descriptor do not establish
//! a verified same SQLite writer-owner. Accordingly no bindable owner,
//! statement accessor, executor or usable completion receipt is exposed.
//! This builder can only produce an explicitly blocked plan from known shapes.

use super::{
    plan_legacy_ordinary_conversion, CopyProjection, LegacyBlocker, LegacyPlanError, LegacyStep,
    LegacyTable, OldTableMetadata,
};

const SAVEPOINT_TEMPLATE: &str = r#"SAVEPOINT userio_legacy_ordinary"#;
const ROLLBACK_TEMPLATE: &str = r#"ROLLBACK TO userio_legacy_ordinary"#;
const RELEASE_TEMPLATE: &str = r#"RELEASE userio_legacy_ordinary"#;
const RENAME_TEMPLATE: &str = r#"ALTER TABLE main.{target} RENAME TO {source}"#;
const TARGET_EMPTY_TEMPLATE: &str = r#"SELECT NOT EXISTS(SELECT 1 FROM main.{target})"#;
// Preserve exact legacy SELECT projection, including the owner parameter.
// It must only be bound from a future verified same-writer owner.
const COPY_TEMPLATE: &str = r#"
INSERT OR IGNORE INTO main.{target}(user_id,{target_columns})
SELECT ?1,{select_columns} FROM main.{source}
"#;
// Legacy OR IGNORE can silently lose records. Require equal row cardinality
// and equality of the complete owner-scoped projected row sets before any
// destructive step. An earlier empty-target check is an independent guard.
const LOSSLESS_TEMPLATE: &str = r#"
SELECT (SELECT COUNT(*) FROM main.{source}) =
       (SELECT COUNT(*) FROM main.{target} WHERE user_id=?1)
 AND NOT EXISTS(
   SELECT ?1,{select_columns} FROM main.{source}
   EXCEPT SELECT user_id,{target_columns} FROM main.{target} WHERE user_id=?1
 )
 AND NOT EXISTS(
   SELECT user_id,{target_columns} FROM main.{target} WHERE user_id=?1
   EXCEPT SELECT ?1,{select_columns} FROM main.{source}
 )
"#;
const DROP_TEMPLATE: &str = r#"DROP TABLE main.{source}"#;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum FixedConversionError {
    CredentialBearingProviderTablePresent,
    Shape(LegacyPlanError),
    UnexpectedPlan,
}

/// No SQL strings are exported. The owning module may eventually use these
/// templates only after the actual verified writer-owner can be supplied.
#[derive(Debug, Eq, PartialEq)]
enum FixedStep {
    Rename(String),
    StageCurrentDataBase,
    CopyWithProof {
        target_empty: String,
        copy: String,
        lossless: String,
        conditional_drop: String,
    },
}

/// A private command sequence, explicitly blocked from execution, not a
/// write receipt. No caller path to the command strings or owner parameter.
pub(crate) struct BlockedLegacySqlPlan {
    steps: Vec<FixedStep>,
    blockers: Vec<LegacyBlocker>,
    savepoint: &'static str,
    rollback_to: &'static str,
    release: &'static str,
}

impl BlockedLegacySqlPlan {
    pub(crate) fn missing(&self) -> &[LegacyBlocker] {
        &self.blockers
    }
    pub(crate) fn step_count(&self) -> usize {
        self.steps.len()
    }
}

// Only private recognized enum names and the fixed projection constants
// obtained from the shape planner enter these substitutions. No supplied
// catalogue SQL, row values or arbitrary identifiers are interpolated.
fn render(template: &str, table: LegacyTable) -> String {
    let (target, source) = table.names();
    template
        .replace("{target}", target)
        .replace("{source}", source)
}

fn render_projection(template: &str, projection: CopyProjection) -> String {
    render(template, projection.table)
        .replace("{target_columns}", projection.target_columns)
        .replace("{select_columns}", projection.select_columns)
}

/// Build the real fixed SQL shapes, not a new effect route. It reuses actual
/// old shape recognition rather than accepting a caller-crafted projection.
/// No opaque writer-owner issuer exists yet, so the result remains blocked.
pub(crate) fn build_blocked_legacy_sql(
    catalogue: &[OldTableMetadata<'_>],
    credential_bearing_provider_table_present: bool,
) -> Result<BlockedLegacySqlPlan, FixedConversionError> {
    if credential_bearing_provider_table_present {
        return Err(FixedConversionError::CredentialBearingProviderTablePresent);
    }
    let plan =
        plan_legacy_ordinary_conversion(catalogue, false).map_err(FixedConversionError::Shape)?;
    if !plan
        .blockers
        .contains(&LegacyBlocker::VerifiedWritableOwnerMissing)
    {
        return Err(FixedConversionError::UnexpectedPlan);
    }
    let mut steps = Vec::new();
    let mut source_steps = plan.steps.into_iter();
    while let Some(step) = source_steps.next() {
        match step {
            LegacyStep::RenameToLegacy(table) => {
                steps.push(FixedStep::Rename(render(RENAME_TEMPLATE, table)))
            }
            LegacyStep::StageCurrentDataBase => steps.push(FixedStep::StageCurrentDataBase),
            LegacyStep::ProposeOwnerBoundCopy(projection) => {
                if !projection.requires_verified_owner_parameter
                    || source_steps.next()
                        != Some(LegacyStep::DropOnlyAfterLosslessProof(projection.table))
                {
                    return Err(FixedConversionError::UnexpectedPlan);
                }
                steps.push(FixedStep::CopyWithProof {
                    target_empty: render(TARGET_EMPTY_TEMPLATE, projection.table),
                    copy: render_projection(COPY_TEMPLATE, projection),
                    lossless: render_projection(LOSSLESS_TEMPLATE, projection),
                    conditional_drop: render(DROP_TEMPLATE, projection.table),
                });
            }
            LegacyStep::DropOnlyAfterLosslessProof(_) => {
                return Err(FixedConversionError::UnexpectedPlan)
            }
        }
    }
    Ok(BlockedLegacySqlPlan {
        steps,
        blockers: plan.blockers,
        savepoint: SAVEPOINT_TEMPLATE,
        rollback_to: ROLLBACK_TEMPLATE,
        release: RELEASE_TEMPLATE,
    })
}

#[cfg(test)]
#[path = "legacy_fixed_conversion_sql_tests.rs"]
mod tests;
