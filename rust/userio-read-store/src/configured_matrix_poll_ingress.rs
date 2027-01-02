//! Actual receipt-owned Matrix direct inbox projection. The captured page
//! remains inside the resulting private object. Only the exact retained
//! writer can stage/commit the ordinary page. No external ACK or route execution.
use super::PrivateMatrixPollError;
use super::ProjectedMatrixPollPage;
use std::time::{SystemTime, UNIX_EPOCH};
use userio_core::matrix_connected_ingress::{
    project_connected_inbox, ProjectedConnectedMatrixInbox,
};

pub(crate) struct PreparedMatrixIngress<'read, 'a, 'endpoint, 'r, 'owner, 'store> {
    page: ProjectedMatrixPollPage<'read, 'a, 'endpoint, 'r, 'owner, 'store>,
    messages: Vec<ProjectedConnectedMatrixInbox>,
}
impl<'read, 'a, 'endpoint, 'r, 'owner, 'store>
    ProjectedMatrixPollPage<'read, 'a, 'endpoint, 'r, 'owner, 'store>
{
    pub(crate) fn prepare_private_ingress(
        self,
    ) -> Result<
        PreparedMatrixIngress<'read, 'a, 'endpoint, 'r, 'owner, 'store>,
        PrivateMatrixPollError,
    > {
        self.captured
            .recheck()
            .map_err(PrivateMatrixPollError::Proof)?;
        let reader = self.captured.binding.endpoint.reader;
        let selected_rooms = self
            .captured
            .response
            .timelines
            .iter()
            .map(|room| room.room_id.as_str())
            .collect::<Vec<_>>();
        let messages = project_connected_inbox(
            &reader.row.account_id,
            &reader.own_user,
            &selected_rooms,
            &self.projection.rows,
            !reader.reconciliation,
            || {
                SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .ok()
                    .map(|duration| duration.as_secs_f64())
            },
        )
        .map_err(|_| PrivateMatrixPollError::InvalidProjection)?;
        self.captured
            .recheck()
            .map_err(PrivateMatrixPollError::Proof)?;
        Ok(PreparedMatrixIngress {
            page: self,
            messages,
        })
    }
}

use crate::configured_owner_principal::configured_inbound_write::{
    page::{
        stage_complete_text_page, CompleteTextIngressRow, DurableTextPageReceipt,
        SelectedPageCursor, StagedCompleteTextPage,
    },
    InboundMessageRow, InboundWriteError, SelectedIngressAccount,
};
use rusqlite::{Connection, Transaction};

/// No caller-supplied event, room, account, cursor, or proof. These ordinary
/// rows are derived from the exact selected captured sync+gap projection.
fn canonical_rows<'a>(
    messages: &'a [ProjectedConnectedMatrixInbox],
    account: &str,
    reconciliation: bool,
) -> Result<Vec<CompleteTextIngressRow<'a>>, InboundWriteError> {
    // The core deduplicates raw Matrix event IDs, but explicit replacement
    // events are projected under the same original local event ID in order.
    // Preserve that sequence for exact ordinary store body edits/readback.
    let mut rows = Vec::with_capacity(messages.len());
    for projected in messages {
        let row = projected.row();
        if row.source != account
            || row.account_ref != account
            || row.conversation_kind != "unknown"
            || row.route_hint != "matrix-read-only"
            || row.reconciliation != reconciliation
        {
            return Err(InboundWriteError::Scope);
        }
        rows.push(CompleteTextIngressRow {
            message: InboundMessageRow {
                message_id: row.message_id,
                peer_id: row.peer_id,
                sender: row.sender,
                body: row.body,
                direction: row.direction,
                received_at: row.received_at,
                sender_is_bot: false,
                edited_at: None,
                provider_read: None,
                provider_reply_to: "",
                provider_thread_id: "",
                reconciliation: row.reconciliation,
                attachments_present: false,
            },
            sender_name: "",
            conversation_title: "",
            conversation_kind: row.conversation_kind,
            attachments: &[],
        });
    }
    Ok(rows)
}

pub(crate) struct StagedSelectedMatrixPage<'ob, 'read, 'a, 'endpoint, 'r, 'owner, 'store> {
    observation: &'ob PreparedMatrixIngress<'read, 'a, 'endpoint, 'r, 'owner, 'store>,
    staged: StagedCompleteTextPage,
}
impl<'read, 'a, 'endpoint, 'r, 'owner, 'store>
    PreparedMatrixIngress<'read, 'a, 'endpoint, 'r, 'owner, 'store>
{
    fn account(&self) -> SelectedIngressAccount<'_> {
        let reader = self.page.captured.binding.endpoint.reader;
        SelectedIngressAccount::Matrix {
            account_ref: &reader.row.account_id,
            credential_ref: &reader.row.reference.0,
            own_user: &reader.own_user,
        }
    }
    fn candidate(&self) -> Option<&str> {
        let next = self.page.captured.response.next_batch.as_str();
        (!next.is_empty()).then_some(next)
    }
    pub(crate) fn is_empty_noop(&self) -> bool {
        self.messages.is_empty() && self.candidate().is_none()
    }
    pub(crate) fn stage_selected_complete<'ob>(
        &'ob self,
        tx: &mut Transaction<'_>,
    ) -> Result<
        StagedSelectedMatrixPage<'ob, 'read, 'a, 'endpoint, 'r, 'owner, 'store>,
        InboundWriteError,
    > {
        self.page
            .captured
            .recheck()
            .map_err(|_| InboundWriteError::Scope)?;
        let reader = self.page.captured.binding.endpoint.reader;
        let prior = reader.row.cursor.as_deref();
        let rows = canonical_rows(
            &self.messages,
            &reader.row.account_id,
            reader.reconciliation,
        )?;
        let staged = stage_complete_text_page(
            tx,
            reader.source.store,
            reader.source.owner,
            self.account(),
            &rows,
            SelectedPageCursor::Matrix {
                prior,
                candidate: self.candidate(),
            },
            |_| {
                self.page
                    .captured
                    .recheck()
                    .map_err(|_| InboundWriteError::Scope)
            },
        )?;
        Ok(StagedSelectedMatrixPage {
            observation: self,
            staged,
        })
    }
}
impl StagedSelectedMatrixPage<'_, '_, '_, '_, '_, '_, '_> {
    pub(crate) fn verify_committed(
        self,
        db: &Connection,
    ) -> Result<DurableTextPageReceipt, InboundWriteError> {
        let observed = self.observation;
        let endpoint = observed.page.captured.binding.endpoint;
        let reader = endpoint.reader;
        let expected = observed.candidate().or(reader.row.cursor.as_deref());
        let key = format!("source_cursor:{}", reader.row.account_id);
        if self.staged.cursor_readback().0 != key || self.staged.cursor_readback().1 != expected {
            return Err(InboundWriteError::Readback);
        }
        self.staged.verify_committed(
            db,
            reader.source.store,
            reader.source.owner,
            observed.account(),
            |_| {
                endpoint
                    .recheck_expected_cursor(expected)
                    .map_err(|_| InboundWriteError::Scope)
            },
        )
    }
}

#[cfg(test)]
#[path = "configured_matrix_poll_ingress_tests.rs"]
mod tests;
