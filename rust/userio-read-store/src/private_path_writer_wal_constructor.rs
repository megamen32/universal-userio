use super::super::super::super::super::super::super::super::{
    begin_staged_migration, main_or_empty_temp,
};
use super::super::super::super::super::super::observe_owner;
use super::super::{check_snapshot_integrity, copy_snapshot_into, MAX_SNAPSHOT_BYTES};
use super::{basic_selected_source, verify_wal_shape, StagedWal};
use crate::auth_base_schema::{stage_auth_schema, AuthBaseSchemaError};
use crate::ordinary_base_order_observation::{
    postbase::{IncompletePostBase, PendingPostBase},
    stage_ordinary_base, stage_ordinary_base_with_owner, OrdinaryBaseObservationError,
};
use rusqlite::{Connection, Transaction};

/// An actual rollback-only constructor rehearsal from the retained stage.
/// Retained file scope or exact isolated snapshot; no constructor marker,
/// activation or write capability.
#[derive(Debug)]
pub(in super::super) enum StagedRehearsalError {
    StageChanged,
    Snapshot,
    Scalar,
    Owner,
    ActivationIndeterminate,
    Auth(AuthBaseSchemaError),
    Ordinary(OrdinaryBaseObservationError),
}
impl StagedWal {
    pub(super) fn recheck_pristine(&self) -> Result<(), StagedRehearsalError> {
        if !basic_selected_source(&self.connection, &self.selected) {
            return Err(StagedRehearsalError::StageChanged);
        }
        if !main_or_empty_temp(&self.connection) {
            return Err(StagedRehearsalError::StageChanged);
        }
        verify_wal_shape(
            &self.connection,
            &self.selected,
            &self.before,
            &self.descriptor,
            &self.header,
            &self.expected,
        )
        .map_err(|_| StagedRehearsalError::StageChanged)
    }

    pub(in super::super) fn rehearse_constructor(
        &self,
    ) -> Result<IncompletePostBase, StagedRehearsalError> {
        use StagedRehearsalError::*;
        self.recheck_pristine()?;
        let mut copy = Connection::open_in_memory().map_err(|_| Snapshot)?;
        copy_snapshot_into(&self.connection, &mut copy, MAX_SNAPSHOT_BYTES)
            .map_err(|_| Snapshot)?;
        self.recheck_pristine()?;
        let marker = |db: &Connection| {
            db.pragma_query_value(None, "user_version", |r| r.get::<_, i64>(0))
                .map_err(|_| Snapshot)
        };
        let source_marker = marker(&self.connection)?;
        if marker(&copy)? != source_marker {
            return Err(Snapshot);
        }
        let before = schema_catalogue(&copy)?;
        if schema_catalogue(&self.connection)? != before {
            return Err(Snapshot);
        }
        let result = run_scoped_constructor(&mut copy, None)?;
        check_snapshot_integrity(&copy).map_err(|_| Snapshot)?;
        if schema_catalogue(&copy)? != before || marker(&copy)? != source_marker {
            return Err(Snapshot);
        }
        self.recheck_pristine()?;
        if schema_catalogue(&self.connection)? != before
            || marker(&self.connection)? != source_marker
        {
            return Err(StageChanged);
        }
        Ok(result)
    }
}

fn schema_catalogue(
    db: &Connection,
) -> Result<Vec<(String, String, String, Option<String>)>, StagedRehearsalError> {
    use StagedRehearsalError::Snapshot;
    let mut query = db
        .prepare("SELECT type,name,tbl_name,sql FROM main.sqlite_schema ORDER BY type,name")
        .map_err(|_| Snapshot)?;
    let rows = query
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))
        .map_err(|_| Snapshot)?;
    rows.collect::<rusqlite::Result<Vec<_>>>()
        .map_err(|_| Snapshot)
}

fn run_scoped_constructor(
    db: &mut Connection,
    owner: Option<&str>,
) -> Result<IncompletePostBase, StagedRehearsalError> {
    use StagedRehearsalError::*;
    let prior = db.query_row("SELECT EXISTS(SELECT 1 FROM pragma_function_list WHERE name='userio_search_text' COLLATE NOCASE)", [], |r| r.get::<_, bool>(0)).map_err(|_| Scalar)?;
    if prior {
        return Err(Scalar);
    }
    let tx = db
        .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
        .map_err(|_| StageChanged)?;
    let scope = begin_staged_migration(&tx).ok_or(StageChanged)?;
    crate::search_text_udf::register_search_text_udf(&tx).map_err(|_| Scalar)?;
    let result = if scope.mark_scalar_owned(&tx) {
        prepare_constructor(tx, owner).and_then(|pending| pending.rollback().map_err(Ordinary))
    } else {
        match tx.rollback() {
            Ok(()) => Err(Scalar),
            Err(err) => Err(Ordinary(OrdinaryBaseObservationError::RollbackFailed(err))),
        }
    };
    // Connection-local registration is outside SQL rollback. Always remove
    // exactly our registration; never remove a pre-existing one.
    let cleanup = db
        .remove_function("userio_search_text", 1)
        .map_err(|_| Scalar);
    drop(scope);
    cleanup?;
    result
}

pub(super) fn prepare_constructor<'a>(
    mut tx: Transaction<'a>,
    owner: Option<&str>,
) -> Result<PendingPostBase<'a>, StagedRehearsalError> {
    use StagedRehearsalError::*;
    tx.set_drop_behavior(rusqlite::DropBehavior::Rollback);
    if let Err(e) = stage_auth_schema(&mut tx) {
        tx.rollback()
            .map_err(|e| Ordinary(OrdinaryBaseObservationError::RollbackFailed(e)))?;
        return Err(Auth(e));
    }
    let base = match owner {
        Some(id) => stage_ordinary_base_with_owner(tx, id),
        None => stage_ordinary_base(tx),
    }
    .map_err(Ordinary)?;
    base.stage_additives()
        .map_err(Ordinary)?
        .stage_postbase_fixed()
        .map_err(Ordinary)
}
impl StagedWal {
    // Execute the same fixed real migration on exactly the retained selected
    // disposable file, not a copy. Until remaining phases and owner custody
    // exist the transaction is strictly noncommittable.
    pub(in super::super) fn stage_file_constructor(
        &mut self,
    ) -> Result<IncompletePostBase, StagedRehearsalError> {
        use StagedRehearsalError::*;
        self.recheck_pristine()?;
        let marker = self
            .connection
            .pragma_query_value(None, "user_version", |r| r.get::<_, i64>(0))
            .map_err(|_| Snapshot)?;
        let before = schema_catalogue(&self.connection)?;
        let actual_owner = observe_owner(&self.connection).ok();
        let result = run_scoped_constructor(
            &mut self.connection,
            actual_owner.as_ref().map(|facts| facts.id.as_str()),
        );
        self.recheck_pristine()?;
        check_snapshot_integrity(&self.connection).map_err(|_| Snapshot)?;
        let after = self
            .connection
            .pragma_query_value(None, "user_version", |r| r.get::<_, i64>(0))
            .map_err(|_| Snapshot)?;
        if after != marker || schema_catalogue(&self.connection)? != before {
            return Err(StageChanged);
        }
        result
    }
}
