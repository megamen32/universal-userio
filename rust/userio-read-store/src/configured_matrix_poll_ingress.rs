//! Actual receipt-owned Matrix direct inbox projection. The captured page
//! remains inside the resulting private object. No sink, admission, ACK,
//! cursor write, content getter or route execution is available.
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
