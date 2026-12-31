//! A real committed writer only for the separately restored, protected
//! staged database. No live ingress, deployment selector or publisher.
use super::super::super::super::super::super::super::super::begin_staged_migration;
use super::super::super::super::super::super::{observe_owner, OwnerFacts};
use super::super::check_snapshot_integrity;
use super::{
    absent, basic_selected_source, constructor::prepare_constructor, inspect_private_main,
    observe_main_database_descriptor, observe_sidecar, read_retained_header, suffix_path,
    StagedRehearsalError, StagedWal,
};

pub(in super::super) struct ActivatedStageWriter {
    stage: StagedWal,
    owner: OwnerFacts,
    marker: i64,
}
impl StagedWal {
    pub(in super::super) fn activate_selected(
        mut self,
    ) -> Result<ActivatedStageWriter, StagedRehearsalError> {
        use StagedRehearsalError::*;
        self.recheck_pristine()?;
        // Obtain the existing owner from the actual retained source before
        // any migration. No request owner string, seed or fabricated bootstrap.
        let owner = observe_owner(&self.connection).map_err(|_| Owner)?;
        let prior = self.connection.query_row(
            "SELECT EXISTS(SELECT 1 FROM pragma_function_list WHERE name='userio_search_text' COLLATE NOCASE)",
            [], |r| r.get::<_, bool>(0)).map_err(|_| Scalar)?;
        if prior {
            return Err(Scalar);
        }
        let tx = self
            .connection
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .map_err(|_| StageChanged)?;
        let scope = begin_staged_migration(&tx).ok_or(StageChanged)?;
        crate::search_text_udf::register_search_text_udf(&tx).map_err(|_| Scalar)?;
        if !scope.mark_scalar_owned(&tx) {
            return Err(Scalar);
        }
        let pending = prepare_constructor(tx, Some(&owner.id))?;
        // Commit becomes possible only after exact existing owner, legacy
        // conversion, all schema/data/marker effects and private file custody.
        let marker = pending.commit_selected_stage(&owner.id).map_err(Ordinary)?;
        drop(scope);
        let activated = ActivatedStageWriter {
            stage: self,
            owner,
            marker,
        };
        activated.recheck().map_err(|_| ActivationIndeterminate)?;
        Ok(activated)
    }
}
impl ActivatedStageWriter {
    pub(in super::super) fn marker(&self) -> i64 {
        self.marker
    }
    fn recheck(&self) -> Result<(), StagedRehearsalError> {
        use StagedRehearsalError::ActivationIndeterminate as Refused;
        let stage = &self.stage;
        let db = &stage.connection;
        if !basic_selected_source(db, &stage.selected) {
            return Err(Refused);
        }
        let now = inspect_private_main(&stage.selected).map_err(|_| Refused)?;
        // A committed migration may grow the database/checkpoint. Keep exact
        // path, inode, protected ancestors, mount and original retained FD.
        if now.chain != stage.before.chain
            || now.file_links != 1
            || observe_main_database_descriptor(&now).ok().as_ref() != Some(&stage.descriptor)
        {
            return Err(Refused);
        }
        let header = read_retained_header(db, now.file_size).map_err(|_| Refused)?;
        if &header[..16] != b"SQLite format 3\0" || header[18..20] != [2, 2] {
            return Err(Refused);
        }
        let integer = |name| {
            db.pragma_query_value(None, name, |r| r.get::<_, i64>(0))
                .map_err(|_| Refused)
        };
        let string = |name| {
            db.pragma_query_value(None, name, |r| r.get::<_, String>(0))
                .map_err(|_| Refused)
        };
        let (busy, checkpoint, limit) = stage.policy.selected_values();
        if string("journal_mode")? != "wal"
            || string("locking_mode")? != "normal"
            || integer("synchronous")? != 1
            || integer("busy_timeout")? != busy
            || integer("wal_autocheckpoint")? != checkpoint
            || integer("journal_size_limit")? != limit
            || integer("query_only")? != 0
            || integer("user_version")? != self.marker
            || observe_owner(db).ok().as_ref() != Some(&self.owner)
            || !super::super::super::super::super::super::super::super::main_or_empty_temp(db)
        {
            return Err(Refused);
        }
        let page_size = integer("page_size")? as u64;
        if !(512..=65536).contains(&page_size) || !page_size.is_power_of_two() {
            return Err(Refused);
        }
        let main = now.chain.last().ok_or(Refused)?;
        let wal = observe_sidecar(&suffix_path(&stage.selected.absolute, "-wal"))
            .map_err(|_| Refused)?
            .ok_or(Refused)?;
        let shm = observe_sidecar(&suffix_path(&stage.selected.absolute, "-shm"))
            .map_err(|_| Refused)?
            .ok_or(Refused)?;
        let valid = |side: &super::ObservedSidecar| {
            let f = &side.metadata;
            f.mount_id == main.mount_id
                && f.filesystem == main.filesystem
                && f.path.device == main.path.device
                && f.path.inode != main.path.inode
                && f.path.uid == main.path.uid
                && f.path.gid == main.path.gid
                && f.path.mode == (libc::S_IFREG as u32 | 0o600)
                && side.links == 1
        };
        if !valid(&wal)
            || !valid(&shm)
            || wal.metadata.path.inode == shm.metadata.path.inode
            || (wal.size != 0 && (wal.size < 32 || (wal.size - 32) % (24 + page_size) != 0))
            || shm.size < 32768
            || shm.size % 32768 != 0
            || !absent(&suffix_path(&stage.selected.absolute, "-journal")).map_err(|_| Refused)?
        {
            return Err(Refused);
        }
        check_snapshot_integrity(db).map_err(|_| Refused)?;
        let scalar = db.query_row("SELECT count(*)=1 AND sum(narg=1 AND flags&2048=2048)=1 FROM pragma_function_list WHERE name='userio_search_text' COLLATE NOCASE", [], |r| r.get::<_,bool>(0)).map_err(|_| Refused)?;
        if !scalar
            || inspect_private_main(&stage.selected).ok().as_ref() != Some(&now)
            || observe_main_database_descriptor(&now).ok().as_ref() != Some(&stage.descriptor)
        {
            return Err(Refused);
        }
        Ok(())
    }
}
