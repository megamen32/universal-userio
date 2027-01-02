//! Exact early endpoint metadata additions on known legacy table shapes.
//! No identity binding values, endpoint selection, grants or backfill.
use super::{
    endpoint_shape, existing_checked, require_isolated, require_prior, EndpointShape,
    TaskMandateOperationsBaseError, OBJECTS,
};
use rusqlite::Transaction;

const ENDPOINT_ADDITIONS:&[(&str,&str)]=&[
    ("task_contact_identity_bindings","ALTER TABLE main.task_contact_identity_bindings ADD COLUMN endpoint_id TEXT NOT NULL DEFAULT ''"),
    ("task_contact_qualifications","ALTER TABLE main.task_contact_qualifications ADD COLUMN endpoint_id TEXT NOT NULL DEFAULT ''"),
];

/// The exact early _data_schema metadata addition after the initial base
/// declarations. No endpoint selection, backfill, identity or row access.
pub(crate) fn stage_task_endpoint_metadata(
    tx: &mut Transaction<'_>,
) -> Result<usize, TaskMandateOperationsBaseError> {
    require_isolated(tx)?;
    require_prior(tx)?;
    for object in OBJECTS {
        if !existing_checked(tx, object)? {
            return Err(TaskMandateOperationsBaseError::IncompatibleObject(
                object.name,
            ));
        }
    }
    let phase = tx.savepoint()?;
    let mut added = 0;
    for &(name, ddl) in ENDPOINT_ADDITIONS {
        let object = OBJECTS
            .iter()
            .find(|object| object.name == name)
            .ok_or(TaskMandateOperationsBaseError::IncompatibleObject(name))?;
        let shape = endpoint_shape(&phase, object)?
            .ok_or(TaskMandateOperationsBaseError::IncompatibleObject(name))?;
        if shape == EndpointShape::LegacyAbsent {
            phase.execute_batch(ddl)?;
            added += 1;
            if endpoint_shape(&phase, object)? != Some(EndpointShape::LegacyAddedEmptyDefault) {
                return Err(TaskMandateOperationsBaseError::IncompatibleObject(name));
            }
        }
        if !existing_checked(&phase, object)? {
            return Err(TaskMandateOperationsBaseError::IncompatibleObject(name));
        }
    }
    phase.commit()?;
    Ok(added)
}
