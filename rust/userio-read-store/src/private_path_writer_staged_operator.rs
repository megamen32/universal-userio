//! Explicit operator-only staged constructor from a newly restored copy.
//! Never selects USERIO_DB_PATH, never starts a listener, never activates a
//! writer or commits a migration. The existing private path model applies.
use super::super::super::super::super::super::super::{effective_process, validate_process};
use super::super::destination::restore_closed_stage;
use super::{
    inspect_private_path, matching_inode_descriptors, observe_main_database_descriptor,
    stage_wal_after_backup, SelectedWriterStartup,
};
use crate::writer_connection_policy::select;
use rusqlite::{Connection, OpenFlags};
use serde_json::{json, Value};
use std::{path::Path, time::Duration};

fn open_restored_writer_stage(
    backup: &Path,
    expected_digest: &str,
    stage_directory: &Path,
    evidence_directory: &Path,
) -> Result<super::StagedWal, &'static str> {
    if !crate::audited_writer_sqlite_compiled_check() {
        return Err("audited SQLite metadata unavailable");
    }
    let owner = effective_process();
    let proc_mount = validate_process(owner).map_err(|_| "private stage process refused")?;
    let restored =
        restore_closed_stage(backup, expected_digest, stage_directory, evidence_directory)
            .map_err(|_| "closed backup restore refused; preserve any existing stage")?;
    restored
        .verify_closed()
        .map_err(|_| "restored stage changed")?;
    let selected = SelectedWriterStartup {
        absolute: restored.path(),
        owner,
    };
    let before = inspect_private_path(&selected).map_err(|_| "restored stage path refused")?;
    let file = &before
        .chain
        .last()
        .ok_or("restored stage path refused")?
        .path;
    if !matching_inode_descriptors(file)
        .map_err(|_| "restored stage descriptor refused")?
        .is_empty()
    {
        return Err("restored stage already opened");
    }
    let connection = Connection::open_with_flags_and_vfs(
        &selected.absolute,
        OpenFlags::SQLITE_OPEN_READ_WRITE
            | OpenFlags::SQLITE_OPEN_NOFOLLOW
            | OpenFlags::SQLITE_OPEN_PRIVATE_CACHE,
        "unix",
    )
    .map_err(|_| "restored stage open refused")?;
    restored
        .verify_opened_path()
        .map_err(|_| "restored stage changed")?;
    let descriptor = observe_main_database_descriptor(&before)
        .map_err(|_| "restored stage descriptor refused")?;
    if validate_process(owner).ok() != Some(proc_mount)
        || inspect_private_path(&selected).ok().as_ref() != Some(&before)
    {
        return Err("restored stage custody changed");
    }
    let busy = std::env::var("USERIO_SQLITE_BUSY_TIMEOUT_MS").ok();
    let checkpoint = std::env::var("USERIO_SQLITE_WAL_AUTOCHECKPOINT_PAGES").ok();
    let limit = std::env::var("USERIO_SQLITE_JOURNAL_SIZE_LIMIT_BYTES").ok();
    let policy = select(busy.as_deref(), checkpoint.as_deref(), limit.as_deref());
    connection
        .busy_timeout(Duration::from_millis(policy.selected_values().0 as u64))
        .map_err(|_| "restored stage busy setup refused")?;
    if observe_main_database_descriptor(&before).ok().as_ref() != Some(&descriptor)
        || inspect_private_path(&selected).ok().as_ref() != Some(&before)
    {
        return Err("restored stage custody changed");
    }
    let staged = stage_wal_after_backup(connection, selected, evidence_directory, 1, policy)
        .map_err(|_| "staged WAL or backup refused; preserve artifacts and do not retry")?;
    Ok(staged)
}

pub(crate) fn rehearse_restored_writer_stage(
    backup: &Path,
    expected_digest: &str,
    stage_directory: &Path,
    evidence_directory: &Path,
) -> Result<Value, &'static str> {
    let mut staged =
        open_restored_writer_stage(backup, expected_digest, stage_directory, evidence_directory)?;
    let result = staged
        .stage_file_constructor()
        .map_err(|_| "staged constructor refused; preserve artifacts and do not retry")?;
    // The returned proof describes the actual rollback-only constructor,
    // not independent backup, deployment admission, live readiness or grants.
    let missing: Vec<String> = result
        .missing
        .iter()
        .map(|value| format!("{value:?}"))
        .collect();
    Ok(json!({
        "status": "incomplete",
        "writer_activated": false,
        "schema_marker": result.additives.base.unchanged_marker,
        "missing": missing,
    }))
}

#[cfg(feature = "raw-http-transport")]
pub(crate) fn activate_restored_writer_stage(
    backup: &Path,
    expected_digest: &str,
    stage_directory: &Path,
    evidence_directory: &Path,
    intent_digest: &str,
) -> Result<super::activation::ActivatedPrimaryStage, &'static str> {
    let owner = effective_process();
    validate_process(owner).map_err(|_| "private activation process refused")?;
    let intent = super::super::destination::read_activation_intent(
        evidence_directory,
        intent_digest,
        expected_digest,
    )
    .map_err(|_| "exact staged activation intent refused")?;
    #[cfg(feature="sms-native-provider-config")]
    let sms_acceptance=intent.sms_acceptance_endpoint().map(super::activation::SmsStageAcceptance::select).transpose()?;
    let mut active =
        open_restored_writer_stage(backup, expected_digest, stage_directory, evidence_directory)?
            .activate_selected()
            .map_err(|_| "selected staged activation refused; preserve artifacts and do not retry")?
            .attach_read_store()
            .map_err(|_| {
                "selected staged read custody refused; preserve artifacts and do not retry"
            })?;
    let (marker, staged_backup_digest) = active
        .activation_evidence()
        .map_err(|_| "staged activation readback refused")?;
    intent.publish(marker, staged_backup_digest).map_err(|_| {
        "staged activation receipt unavailable; preserve artifacts and do not retry"
    })?;
    #[cfg(feature="sms-native-provider-config")]
    active.set_sms_acceptance(sms_acceptance);
    Ok(active)
}
