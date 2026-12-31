//! Pure direct InboxMessage relation used by the legacy connected Matrix
//! worker. This is not the external JSON inbox decoder: the worker calls
//! InboxMessage directly, preserving body whitespace and signed timestamps.
//! No admission, receipt, effect or cursor. Untrusted normalized data view only.
use crate::matrix_adapter_core::{Direction, Message};
use crate::matrix_connected_metadata::{project_connected, CursorPresence};
use serde_json::Value;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MatrixIngressProjectionError {
    InvalidRow,
    ScopeMismatch,
    Timestamp,
}

pub struct ProjectedConnectedMatrixInbox {
    source: String,
    account_ref: String,
    message_id: String,
    sender: String,
    body: String,
    received_at: f64,
    peer_id: String,
    direction: Direction,
    conversation_kind: &'static str,
    route_hint: &'static str,
    reconciliation: bool,
}

/// Pure normalized input data, not a selected provider receipt. The
/// backend only stages it from its actual retained captured Matrix page.
pub struct MatrixInboxRow<'a> {
    pub source: &'a str,
    pub account_ref: &'a str,
    pub message_id: &'a str,
    pub sender: &'a str,
    pub body: &'a str,
    pub received_at: f64,
    pub peer_id: &'a str,
    pub direction: &'static str,
    pub conversation_kind: &'static str,
    pub route_hint: &'static str,
    pub reconciliation: bool,
}
impl ProjectedConnectedMatrixInbox {
    pub fn row(&self) -> MatrixInboxRow<'_> {
        MatrixInboxRow {
            source: &self.source,
            account_ref: &self.account_ref,
            message_id: &self.message_id,
            sender: &self.sender,
            body: &self.body,
            received_at: self.received_at,
            peer_id: &self.peer_id,
            direction: match self.direction {
                Direction::Incoming => "incoming",
                Direction::Outgoing => "outgoing",
            },
            conversation_kind: self.conversation_kind,
            route_hint: self.route_hint,
            reconciliation: self.reconciliation,
        }
    }
}

fn text<'a>(row: &'a Value, key: &str) -> Result<&'a str, MatrixIngressProjectionError> {
    row.get(key)
        .and_then(Value::as_str)
        .ok_or(MatrixIngressProjectionError::InvalidRow)
}

/// Pure transformation only. The caller must retain independently verified
/// account/room membership and current source receipt; this function cannot
/// mint or expose an actionable ingress record.
pub fn project_connected_inbox(
    source: &str,
    own_sender: &str,
    selected_rooms: &[&str],
    rows: &[Value],
    cursor_present: bool,
    mut wall_time: impl FnMut() -> Option<f64>,
) -> Result<Vec<ProjectedConnectedMatrixInbox>, MatrixIngressProjectionError> {
    if source.is_empty() || own_sender.is_empty() {
        return Err(MatrixIngressProjectionError::ScopeMismatch);
    }
    let mut result = Vec::with_capacity(rows.len());
    for row in rows {
        if row.as_object().is_none_or(|object| object.len() != 6) {
            return Err(MatrixIngressProjectionError::InvalidRow);
        }
        let room_id = text(row, "room_id")?;
        let event_id = text(row, "event_id")?;
        let sender = text(row, "sender")?;
        let body = text(row, "body")?;
        if room_id.is_empty()
            || event_id.is_empty()
            || sender.is_empty()
            || !selected_rooms.contains(&room_id)
        {
            return Err(MatrixIngressProjectionError::ScopeMismatch);
        }
        let direction = match text(row, "direction")? {
            "incoming" if sender != own_sender => Direction::Incoming,
            "outgoing" if sender == own_sender => Direction::Outgoing,
            _ => return Err(MatrixIngressProjectionError::ScopeMismatch),
        };
        let received_at = row
            .get("received_at")
            .and_then(Value::as_f64)
            .filter(|value| value.is_finite())
            .ok_or(MatrixIngressProjectionError::Timestamp)?;
        let message = Message {
            room_id,
            event_id,
            sender,
            body,
            received_at,
            direction,
        };
        let metadata = project_connected(
            source,
            &message,
            if cursor_present {
                CursorPresence::Present
            } else {
                CursorPresence::Missing
            },
            if received_at == 0. { wall_time() } else { None },
        )
        .map_err(|_| MatrixIngressProjectionError::Timestamp)?;
        result.push(ProjectedConnectedMatrixInbox {
            source: metadata.source.to_owned(),
            account_ref: metadata.account_ref.to_owned(),
            message_id: metadata.local_message_id,
            sender: metadata.sender.to_owned(),
            body: message.body.to_owned(),
            received_at: metadata.received_at,
            peer_id: metadata.peer_id.to_owned(),
            direction: metadata.direction,
            conversation_kind: metadata.conversation_kind,
            route_hint: metadata.route_hint,
            reconciliation: metadata.reconciliation,
        });
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn exact_connected_direct_inbox_and_negative_scope() {
        let own = "@own:fixture.invalid";
        let room = "!room:fixture.invalid";
        let rows = [
            json!({"room_id":room,"event_id":"$one","sender":own,
            "body":"  fictional  ","received_at":0.,"direction":"outgoing"}),
            json!({"room_id":room,"event_id":"$two","sender":"@other:fixture.invalid",
            "body":"fictional","received_at":-1.,"direction":"incoming"}),
        ];
        let mut clock_calls = 0;
        let got = project_connected_inbox("matrix:fixture", own, &[room], &rows, false, || {
            clock_calls += 1;
            Some(12.)
        })
        .ok()
        .unwrap();
        assert_eq!(clock_calls, 1);
        assert_eq!(got[0].message_id, "!room:fixture.invalid:$one");
        assert_eq!(got[0].source, "matrix:fixture");
        assert_eq!(got[0].account_ref, "matrix:fixture");
        assert_eq!(got[0].sender, own);
        assert_eq!(got[0].body, "  fictional  ");
        assert_eq!(got[0].received_at, 12.);
        assert_eq!(got[0].peer_id, room);
        assert_eq!(got[0].direction, Direction::Outgoing);
        assert_eq!(got[0].conversation_kind, "unknown");
        assert_eq!(got[0].route_hint, "matrix-read-only");
        assert!(got[0].reconciliation);
        assert_eq!(got[1].received_at, -1.);
        assert!(
            !project_connected_inbox("matrix:fixture", own, &[room], &rows, true, || Some(12.))
                .ok()
                .unwrap()[0]
                .reconciliation
        );
        assert!(
            project_connected_inbox("matrix:fixture", own, &[], &rows, true, || Some(12.)).is_err()
        );
        assert!(
            project_connected_inbox("matrix:fixture", own, &[room], &rows, true, || None).is_err()
        );
        let mut foreign = rows.clone();
        foreign[0]["direction"] = json!("incoming");
        assert!(
            project_connected_inbox("matrix:fixture", own, &[room], &foreign, true, || Some(12.))
                .is_err()
        );
    }
}

#[cfg(test)]
#[test]
fn actual_pure_matrix_projection_exposes_only_untrusted_normalized_row_for_writer() {
    let own = "@owner:fixture.invalid";
    let rows = [
        serde_json::json!({"room_id":"!room:fixture.invalid","event_id":"$one","sender":own,"body":"  fixture  ","received_at":-2.0,"direction":"outgoing"}),
    ];
    let projected = project_connected_inbox(
        "matrix:fixture",
        own,
        &["!room:fixture.invalid"],
        &rows,
        true,
        || None,
    )
    .unwrap();
    let row = projected[0].row();
    assert_eq!(row.message_id, "!room:fixture.invalid:$one");
    assert_eq!(row.peer_id, "!room:fixture.invalid");
    assert_eq!(row.body, "  fixture  ");
    assert_eq!(row.received_at, -2.0);
    assert_eq!(row.direction, "outgoing");
    assert!(!row.reconciliation);
}
