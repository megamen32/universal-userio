//! Durable connected VK slot runner; no writer transaction during provider reads.
use super::{
    history::{DialogScope, VkMedia},
    Error, ObservedVkDialogPage, RetainedVkPersonal,
    ReadStore, SelectedVkSlot, VerifiedConfiguredOwner,
};

use super::super::configured_connected_poll_source::{
    ConnectedSlotRunFailure, ConnectedSlotRunFailureReason as Failure, ConnectedSlotRunReceipt,
};
use super::super::configured_inbound_write::{
    page::{
        stage_complete_text_page, CompleteTextIngressRow,
        MaxIngressAttachment, SelectedPageCursor,
    },
    InboundMessageRow, InboundWriteError, SelectedIngressAccount,
};
use rusqlite::{params, Connection, TransactionBehavior};

impl RetainedVkPersonal<'_, '_, '_> {
    fn verify_writer_account(&self, db: &Connection) -> Result<(), Error> {
        let mut statement=db.prepare("SELECT provider,credential_ref,enabled,can_read FROM main.provider_accounts WHERE user_id=?1 COLLATE BINARY AND id=?2 COLLATE BINARY LIMIT 2").map_err(|_|Error::SourceUnavailable)?;
        let mut rows = statement
            .query(params![self.row.user, self.row.account])
            .map_err(|_| Error::SourceUnavailable)?;
        let row = rows
            .next()
            .map_err(|_| Error::SourceUnavailable)?
            .ok_or(Error::Changed)?;
        let (provider, credential, enabled, read): (String, String, i64, i64) = (
            row.get(0).map_err(|_| Error::Changed)?,
            row.get(1).map_err(|_| Error::Changed)?,
            row.get(2).map_err(|_| Error::Changed)?,
            row.get(3).map_err(|_| Error::Changed)?,
        );
        if rows.next().map_err(|_| Error::Changed)?.is_some()
            || provider != "vk"
            || credential != self.row.credential
            || enabled != 1
            || read != 1
        {
            return Err(Error::Changed);
        }
        Ok(())
    }
}
fn failure_reason(error: Error) -> Failure {
    match error {
        Error::Changed => Failure::CustodyChanged,
        Error::Scope => Failure::UnsupportedObservation,
        Error::SourceUnavailable => Failure::SourceUnavailable,
        _ => Failure::ObservationFailed,
    }
}
fn dialog_cursor_state(
    db: &Connection,
    user: &str,
    key: &str,
) -> Result<Option<(String, f64)>, Error> {
    let mut statement=db.prepare("SELECT value,updated_at FROM main.user_preferences WHERE user_id=?1 COLLATE BINARY AND key=?2 COLLATE BINARY LIMIT 2").map_err(|_|Error::SourceUnavailable)?;
    let mut rows = statement
        .query(params![user, key])
        .map_err(|_| Error::SourceUnavailable)?;
    let Some(row) = rows.next().map_err(|_| Error::SourceUnavailable)? else {
        return Ok(None);
    };
    let value: (String, f64) = (
        row.get(0).map_err(|_| Error::Scope)?,
        row.get(1).map_err(|_| Error::Scope)?,
    );
    if !value.1.is_finite() || rows.next().map_err(|_| Error::Scope)?.is_some() {
        return Err(Error::Scope);
    }
    Ok(Some(value))
}
fn rotate_dialog_cursor(
    source: &RetainedVkPersonal<'_, '_, '_>,
    page: &ObservedVkDialogPage,
    completed: &[(DialogScope, Option<String>, bool)],
    next: u64,
    writer: &mut Connection,
) -> Result<bool, Failure> {
    let value = next.to_string();
    let key = source.dialog_key();
    let selected = source
        .owner
        .current_identity(source.store)
        .map_err(|_| Failure::CustodyChanged)?;
    source.verify_page(page).map_err(failure_reason)?;
    let tx = writer
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|_| Failure::IngressUnavailable)?;
    if source
        .owner
        .observe_current_writer_identity(&tx)
        .map_err(|_| Failure::CustodyChanged)?
        != *selected
    {
        return Err(Failure::CustodyChanged);
    }
    source.verify_writer_account(&tx).map_err(failure_reason)?;
    for (desc, expected, require_room) in completed {
        source
            .verify_dialog_scope(&tx, desc, expected.as_deref(), *require_room)
            .map_err(failure_reason)?;
        source
            .verify_dialog_scope(
                &source.store.connection,
                desc,
                expected.as_deref(),
                *require_room,
            )
            .map_err(failure_reason)?;
    }
    let before = dialog_cursor_state(&tx, &page.user, &key).map_err(failure_reason)?;
    if before.as_ref().map(|v| v.0.as_str()) != page.prior.as_deref() {
        return Err(Failure::CustodyChanged);
    }
    let changed = before.as_ref().map(|v| v.0.as_str()) != Some(value.as_str());
    let expected_at = if changed {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_err(|_| Failure::IngressUnavailable)?
            .as_secs_f64();
        let count=match before {
            Some((ref raw,at))=>{
                tx.execute("UPDATE main.user_preferences SET value=?1,updated_at=?2 WHERE user_id=?3 COLLATE BINARY AND key=?4 COLLATE BINARY AND value=?5 COLLATE BINARY AND updated_at=?6",params![value,now,page.user,key,raw,at])
            }
            None=>tx.execute("INSERT INTO main.user_preferences(user_id,key,value,updated_at) VALUES(?1,?2,?3,?4)",params![page.user,key,value,now]),
        }.map_err(|_|Failure::IngressUnavailable)?;
        if count != 1 {
            return Err(Failure::CustodyChanged);
        }
        now
    } else {
        before.ok_or(Failure::CustodyChanged)?.1
    };
    let expected = Some((value, expected_at));
    if dialog_cursor_state(&tx, &page.user, &key).map_err(failure_reason)? != expected {
        return Err(Failure::CommitOrReadbackFailed);
    }
    source.verify_page(page).map_err(failure_reason)?;
    tx.commit().map_err(|_| Failure::CommitOrReadbackFailed)?;
    source
        .recheck()
        .map_err(|_| Failure::CommitOrReadbackFailed)?;
    let writer_read = writer
        .unchecked_transaction()
        .map_err(|_| Failure::CommitOrReadbackFailed)?;
    let reader_read = source
        .store
        .connection
        .unchecked_transaction()
        .map_err(|_| Failure::CommitOrReadbackFailed)?;
    if source
        .owner
        .observe_current_writer_identity(&writer_read)
        .map_err(|_| Failure::CommitOrReadbackFailed)?
        != *selected
    {
        return Err(Failure::CommitOrReadbackFailed);
    }
    for db in [&*writer_read, &*reader_read] {
        source
            .verify_writer_account(db)
            .map_err(|_| Failure::CommitOrReadbackFailed)?;
        if dialog_cursor_state(db, &page.user, &key).map_err(|_| Failure::CommitOrReadbackFailed)?
            != expected
        {
            return Err(Failure::CommitOrReadbackFailed);
        }
        for (desc, expected, require_room) in completed {
            source
                .verify_dialog_scope(db, desc, expected.as_deref(), *require_room)
                .map_err(|_| Failure::CommitOrReadbackFailed)?;
        }
    }
    reader_read
        .rollback()
        .map_err(|_| Failure::CommitOrReadbackFailed)?;
    writer_read
        .rollback()
        .map_err(|_| Failure::CommitOrReadbackFailed)?;
    source
        .recheck()
        .map_err(|_| Failure::CommitOrReadbackFailed)?;
    Ok(changed)
}

/// Actual selected connected personal slot: at most five changed dialogs,
/// complete bounded catch-up per peer and durable rows/cursor before rotation.
/// No hold of the writer transaction during provider reads or rate waits.
pub(crate) fn run_selected_vk_slot<'a, 'owner, 'store>(
    store: &'store ReadStore,
    owner: &'owner VerifiedConfiguredOwner<'store>,
    slot: SelectedVkSlot<'a, 'owner, 'store>,
    writer: &mut Connection,
) -> Result<ConnectedSlotRunReceipt, ConnectedSlotRunFailure> {
    let mut verified = ConnectedSlotRunReceipt::default();
    let mut source = RetainedVkPersonal::prepare(store, owner, slot)
        .map_err(|e| verified.failure(failure_reason(e)))?;
    let selected = owner
        .current_identity(store)
        .map_err(|_| verified.failure(Failure::CustodyChanged))?;
    if owner
        .observe_current_writer_identity(writer)
        .map_err(|_| verified.failure(Failure::CustodyChanged))?
        != *selected
    {
        return Err(verified.failure(Failure::CustodyChanged));
    }
    source
        .verify_writer_account(writer)
        .map_err(|e| verified.failure(failure_reason(e)))?;
    let page = source
        .observe_dialog_page()
        .map_err(|e| verified.failure(failure_reason(e)))?;
    let mut completed = Vec::new();
    let mut processed = 0;
    let mut next_offset = page
        .offset
        .checked_add(page.items.len() as u64)
        .ok_or_else(|| verified.failure(Failure::UnsupportedObservation))?;
    for index in 0..page.items.len() {
        let desc = source
            .dialog_scope(&page, index)
            .map_err(|e| verified.failure(failure_reason(e)))?;
        if desc.latest <= desc.previous {
            let expected = desc.prior_raw.clone();
            let require_room = desc.previous > 0;
            completed.push((desc, expected, require_room));
            continue;
        }
        if processed >= 5 {
            next_offset = page
                .offset
                .checked_add(index as u64)
                .ok_or_else(|| verified.failure(Failure::UnsupportedObservation))?;
            break;
        }
        let (rows, candidate) = source
            .observe_history(&page, index, &desc)
            .map_err(|e| verified.failure(failure_reason(e)))?;
        let peer = desc.peer.to_string();
        let ids: Vec<_> = rows
            .iter()
            .map(|row| format!("{}|{}:{}", source.row.account, peer, row.id))
            .collect();
        let descriptors: Vec<Vec<_>> = rows
            .iter()
            .map(|row| row.attachments.iter().map(VkMedia::descriptor).collect())
            .collect();
        let rows: Vec<_> = rows
            .iter()
            .zip(&ids)
            .zip(&descriptors)
            .map(|((row, id), attachments)| CompleteTextIngressRow {
                message: InboundMessageRow {
                    message_id: id,
                    peer_id: &peer,
                    sender: &row.sender,
                    body: &row.body,
                    direction: row.direction,
                    received_at: row.received_at,
                    sender_is_bot: false,
                    edited_at: row.edited_at,
                    provider_read: row.provider_read,
                    provider_reply_to: "",
                    provider_thread_id: "",
                    reconciliation: desc.previous == 0,
                    attachments_present: !attachments.is_empty(),
                },
                sender_name: &row.sender_name,
                conversation_title: &desc.title,
                conversation_kind: desc.kind,
                attachments,
            })
            .collect();
        let account = SelectedIngressAccount::Vk {
            account_ref: &source.row.account,
            credential_ref: &source.row.credential,
            peer_id: &peer,
        };
        let mut tx = writer
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|_| verified.failure(Failure::CommitOrReadbackFailed))?;
        let staged = stage_complete_text_page(
            &mut tx,
            store,
            owner,
            account,
            &rows,
            SelectedPageCursor::Vk {
                prior: desc.prior_raw.as_deref(),
                candidate,
            },
            |db| {
                source
                    .verify_page(&page)
                    .map_err(|_| InboundWriteError::Scope)?;
                source
                    .verify_dialog_scope(db, &desc, desc.prior_raw.as_deref(), true)
                    .map_err(|_| InboundWriteError::Scope)?;
                source
                    .verify_dialog_scope(&store.connection, &desc, desc.prior_raw.as_deref(), false)
                    .map_err(|_| InboundWriteError::Scope)?;
                Ok(())
            },
        );
        let staged = match staged {
            Ok(staged) => staged,
            Err(error) => {
                tx.rollback()
                    .map_err(|_| verified.failure(Failure::CommitOrReadbackFailed))?;
                return Err(verified.failure(match error {
                    InboundWriteError::Scope => Failure::CustodyChanged,
                    InboundWriteError::Unsupported => Failure::UnsupportedObservation,
                    _ => Failure::IngressUnavailable,
                }));
            }
        };
        tx.commit()
            .map_err(|_| verified.failure(Failure::CommitOrReadbackFailed))?;
        let candidate = candidate.to_string();
        let durable = staged
            .verify_committed(writer, store, owner, account, |db| {
                source
                    .verify_page(&page)
                    .map_err(|_| InboundWriteError::Readback)?;
                source
                    .verify_dialog_scope(db, &desc, Some(&candidate), true)
                    .map_err(|_| InboundWriteError::Readback)
            })
            .map_err(|_| verified.failure(Failure::CommitOrReadbackFailed))?;
        verified.record_durable(durable);
        drop(rows);
        drop(ids);
        completed.push((desc, Some(candidate), true));
        processed += 1;
    }
    if page.items.is_empty() || next_offset >= page.total {
        next_offset = 0;
    }
    let changed = rotate_dialog_cursor(&source, &page, &completed, next_offset, writer)
        .map_err(|reason| verified.failure(reason))?;
    verified.cursor_changes += usize::from(changed);
    if page.items.is_empty() {
        verified.empty_pages += 1;
    }
    Ok(verified)
}
