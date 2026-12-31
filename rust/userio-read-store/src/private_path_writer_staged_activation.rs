//! A real committed writer only for the separately restored, protected
//! staged database. No live ingress, deployment selector or publisher.
use super::super::super::super::super::super::super::super::begin_staged_migration;
use super::super::super::super::super::super::super::observe_database_role_descriptor;
use super::super::super::super::super::super::{observe_owner, OwnerFacts};
use super::super::check_snapshot_integrity;
use super::{
    absent, basic_selected_source, constructor::prepare_constructor, inspect_private_main,
    matching_inode_descriptors, observe_main_database_descriptor, observe_sidecar_roles,
    read_retained_header, suffix_path, ObservedSidecar, PrivatePathFacts,
    RetainedDatabaseDescriptor, StagedRehearsalError, StagedWal,
};
use crate::{ReadStore,read_process_startup::trusted_composition::NativeReadRuntimeHandle};
use rusqlite::{Connection, OpenFlags};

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
        activated
            .recheck(None, true)
            .map_err(|_| ActivationIndeterminate)?;
        Ok(activated)
    }
}
impl ActivatedStageWriter {
    pub(in super::super) fn marker(&self) -> i64 {
        self.marker
    }
    fn main_roles_match(&self, facts: &PrivatePathFacts, read: Option<&StageReadBinding>) -> bool {
        let writer = &self.stage.descriptor;
        let Some(read) = read else {
            return observe_main_database_descriptor(facts).ok().as_ref() == Some(writer);
        };
        let Some(main) = facts.chain.last() else {
            return false;
        };
        let Ok(mut fds) = matching_inode_descriptors(&main.path) else {
            return false;
        };
        fds.sort_unstable();
        let mut expected = [writer.number, read.descriptor.number];
        expected.sort_unstable();
        fds.as_slice() == expected.as_slice()
            && observe_database_role_descriptor(facts, writer.number, libc::O_RDWR)
                .ok()
                .as_ref()
                == Some(writer)
            && observe_database_role_descriptor(facts, read.descriptor.number, libc::O_RDONLY)
                .ok()
                .as_ref()
                == Some(&read.descriptor)
            && read.runtime.retained_stage_store().connection.path() == self.stage.selected.absolute.to_str()
            && read.runtime.retained_stage_store().connection.is_readonly("main").ok() == Some(true)
            && read.runtime.retained_stage_store().connection.is_autocommit()
            && read.runtime.retained_stage_store().connection.query_row("PRAGMA query_only",[],|r|r.get::<_,bool>(0)).ok()==Some(true)
    }
    pub(in super::super) fn attach_read_store(
        self,
    ) -> Result<ActivatedPrimaryStage, StagedRehearsalError> {
        use StagedRehearsalError::ActivationIndeterminate as Refused;
        self.recheck(None, false)?;
        let stage = &self.stage;
        let reader = Connection::open_with_flags_and_vfs(
            &stage.selected.absolute,
            OpenFlags::SQLITE_OPEN_READ_ONLY
                | OpenFlags::SQLITE_OPEN_NOFOLLOW
                | OpenFlags::SQLITE_OPEN_PRIVATE_CACHE,
            "unix",
        )
        .map_err(|_| Refused)?;
        reader
            .busy_timeout(std::time::Duration::from_millis(
                stage.policy.selected_values().0 as u64,
            ))
            .map_err(|_| Refused)?;
        // Force actual SQLite read-side custody and WAL/SHM observation,
        // never infer it from a pathname or supplied connection.
        reader
            .query_row("SELECT count(*) FROM main.sqlite_schema", [], |r| {
                r.get::<_, i64>(0)
            })
            .map_err(|_| Refused)?;
        let now = inspect_private_main(&stage.selected).map_err(|_| Refused)?;
        let main = now.chain.last().ok_or(Refused)?;
        let files = matching_inode_descriptors(&main.path).map_err(|_| Refused)?;
        if files.len() != 2 || !files.contains(&stage.descriptor.number) {
            return Err(Refused);
        }
        let number = *files
            .iter()
            .find(|&&n| n != stage.descriptor.number)
            .ok_or(Refused)?;
        let descriptor =
            observe_database_role_descriptor(&now, number, libc::O_RDONLY).map_err(|_| Refused)?;
        let runtime=NativeReadRuntimeHandle::from_retained_stage_reader(ReadStore {connection:reader})
            .map_err(|_|Refused)?;
        let wal = observe_sidecar_roles(&suffix_path(&stage.selected.absolute, "-wal"), 2)
            .map_err(|_| Refused)?
            .ok_or(Refused)?;
        let shm = observe_sidecar_roles(&suffix_path(&stage.selected.absolute, "-shm"), 2)
            .map_err(|_| Refused)?
            .ok_or(Refused)?;
        let read = StageReadBinding {
            runtime,
            descriptor,
            wal,
            shm,
        };
        self.recheck(Some(&read), false)?;
        Ok(ActivatedPrimaryStage { writer: self, read, #[cfg(feature="sms-native-provider-config")] sms_acceptance:None })
    }
    fn recheck(
        &self,
        read: Option<&StageReadBinding>,
        integrity: bool,
    ) -> Result<(), StagedRehearsalError> {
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
            || !self.main_roles_match(&now, read)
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
        let wal = observe_sidecar_roles(
            &suffix_path(&stage.selected.absolute, "-wal"),
            if read.is_some() { 2 } else { 1 },
        )
        .map_err(|_| Refused)?
        .ok_or(Refused)?;
        let shm = observe_sidecar_roles(
            &suffix_path(&stage.selected.absolute, "-shm"),
            if read.is_some() { 2 } else { 1 },
        )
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
        if let Some(read) = read {
            if wal.metadata != read.wal.metadata
                || wal.fds != read.wal.fds
                || shm.metadata != read.shm.metadata
                || shm.fds != read.shm.fds
            {
                return Err(Refused);
            }
        }
        if integrity {
            check_snapshot_integrity(db).map_err(|_| Refused)?;
        }
        let scalar = db.query_row("SELECT count(*)=1 AND sum(narg=1 AND flags&2048=2048)=1 FROM pragma_function_list WHERE name='userio_search_text' COLLATE NOCASE", [], |r| r.get::<_,bool>(0)).map_err(|_| Refused)?;
        if !scalar
            || inspect_private_main(&stage.selected).ok().as_ref() != Some(&now)
            || !self.main_roles_match(&now, read)
        {
            return Err(Refused);
        }
        Ok(())
    }
}

struct StageReadBinding {
    runtime: NativeReadRuntimeHandle,
    descriptor: RetainedDatabaseDescriptor,
    wal: ObservedSidecar,
    shm: ObservedSidecar,
}
pub(crate) struct ActivatedPrimaryStage {
    writer: ActivatedStageWriter,
    read: StageReadBinding,
    #[cfg(feature="sms-native-provider-config")]
    sms_acceptance:Option<SmsStageAcceptance>,
}
#[cfg(feature="sms-native-provider-config")]
pub(super) struct SmsStageAcceptance {
    endpoint:String,
    interval:f64,
    next_due:f64,
    failures:u32,
    poisoned:bool,
}
#[cfg(feature="sms-native-provider-config")]
impl SmsStageAcceptance {
    pub(super) fn select(endpoint:&str)->Result<Self,&'static str>{
        let selected=std::env::var("USERIO_SMS_GATEWAY_URL").map_err(|_|"selected SMS fixture unavailable")?;
        if selected!=endpoint || std::env::var("USERIO_SMS_GATEWAY_TOKEN").ok().filter(|v|!v.is_empty()).is_none(){
            return Err("selected SMS fixture changed");
        }
        let interval=std::env::var("USERIO_SMS_POLL_INTERVAL_SECONDS").unwrap_or_else(|_|"5".to_owned()).trim().parse::<f64>().map_err(|_|"invalid SMS fixture interval")?;
        if !interval.is_finite()||interval<=0.0||interval>3600.0{return Err("invalid SMS fixture interval");}
        Ok(Self{endpoint:endpoint.to_owned(),interval,next_due:0.,failures:0,poisoned:false})
    }
    fn observe(&mut self, completed_at:f64, failed:bool)->Result<(),&'static str>{
        if !completed_at.is_finite(){self.poisoned=true;return Err("SMS worker clock unavailable");}
        let delay=if failed{
            self.failures=self.failures.saturating_add(1);
            self.interval.max(2_f64.powi(self.failures.min(6) as i32)).min(60.)
        }else{self.failures=0;self.interval};
        self.next_due=completed_at+delay;
        if !self.next_due.is_finite(){self.poisoned=true;return Err("SMS worker clock unavailable");}
        Ok(())
    }
}
impl ActivatedPrimaryStage {
    pub(in super::super) fn activation_evidence(
        &self,
    ) -> Result<(i64, &str), StagedRehearsalError> {
        self.writer.recheck(Some(&self.read), false)?;
        Ok((self.writer.marker, self.writer.stage.backup.evidence().3))
    }
    #[cfg(feature = "raw-http-transport")]
    pub(crate) fn verify_poll_read_owner(&self, store: &ReadStore)
        -> Result<(&str, &str, usize), StagedRehearsalError> {
        if !std::ptr::eq(store, self.read.runtime.retained_stage_store()) {
            return Err(StagedRehearsalError::ActivationIndeterminate);
        }
        self.writer.recheck(Some(&self.read), false)?;
        Ok((&self.writer.owner.id, &self.writer.owner.username, &self.writer.stage.connection as *const Connection as usize))
    }

    #[cfg(feature = "raw-http-transport")]
    pub(crate) fn with_connected_owner<R>(
        &mut self,
        call: impl FnOnce(
            &ReadStore, &crate::configured_owner_principal::VerifiedConfiguredOwner<'_>,
            &mut Connection,
        ) -> R,
    ) -> Result<R, StagedRehearsalError> {
        let store = self.read.runtime.retained_stage_store();
        let owner = store.observe_retained_stage_owner(self)
            .map_err(|_| StagedRehearsalError::ActivationIndeterminate)?;
        let result = call(store, &owner, &mut self.writer.stage.connection);
        self.writer.recheck(Some(&self.read), false)?;
        owner.current_identity(store)
            .map_err(|_| StagedRehearsalError::ActivationIndeterminate)?;
        Ok(result)
    }

    #[cfg(feature="sms-native-provider-config")]
    pub(super) fn set_sms_acceptance(&mut self, worker:Option<SmsStageAcceptance>){self.sms_acceptance=worker;}

    /// Only the exact private activation intent can select this isolated
    /// worker. Ordinary stage rehearsal/listener never polls from env alone.
    #[cfg(all(feature="raw-http-transport",feature="sms-native-provider-config"))]
    pub(crate) fn poll_sms_acceptance(&mut self,mut clock:impl FnMut()->f64)->Result<(),&'static str>{
        let Some(mut worker)=self.sms_acceptance.take() else{return Ok(());};
        let now=clock();
        let outcome=(||{
            if worker.poisoned || !now.is_finite(){return Err("SMS worker requires recovery");}
            if now<worker.next_due{return Ok(());}
            if std::env::var("USERIO_SMS_GATEWAY_URL").ok().as_deref()!=Some(worker.endpoint.as_str()){
                worker.poisoned=true;return Err("selected SMS fixture changed");
            }
            let actual=self.with_connected_owner(|store,owner,writer|crate::configured_owner_principal::configured_sms_enrollment_observation::run_selected_sms_history(store,owner,writer,None)).map_err(|_|"SMS worker custody changed")?;
            let failed=match actual{
                Ok(_)=>false,
                Err(error) if error.reason.fatal()=>{worker.poisoned=true;return Err("SMS worker commit or readback indeterminate");}
                Err(_)=>true,
            };
            worker.observe(clock(),failed)
        })();
        if outcome.is_err(){worker.poisoned=true;}
        self.sms_acceptance=Some(worker);
        outcome
    }

    pub(crate) fn with_read_runtime<R>(&self,call:impl FnOnce(&NativeReadRuntimeHandle)->R)
        ->Result<R,StagedRehearsalError> {
        self.writer.recheck(Some(&self.read),false)?;
        let result=call(&self.read.runtime);
        self.writer.recheck(Some(&self.read),false)?;
        Ok(result)
    }

    // Only the actual stage producer creates this handle. Every dispatch
    // receives the exact read connection and still-retained writer together.
    pub(crate) fn with_primary<R>(
        &mut self,
        call: impl FnOnce(&ReadStore, &mut Connection) -> R,
    ) -> Result<R, StagedRehearsalError> {
        self.with_primary_runtime(|runtime, writer| call(runtime.retained_stage_store(), writer))
    }

    /// The same activated read runtime owns the existing search coverage cache.
    /// No secondary reader or per-request replacement is opened.
    pub(crate) fn with_primary_runtime<R>(
        &mut self,
        call: impl FnOnce(&NativeReadRuntimeHandle, &mut Connection) -> R,
    ) -> Result<R, StagedRehearsalError> {
        self.writer.recheck(Some(&self.read), false)?;
        let result = call(&self.read.runtime, &mut self.writer.stage.connection);
        self.writer.recheck(Some(&self.read), false)?;
        Ok(result)
    }
}
