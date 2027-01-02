//! Receipt-owned registered Matrix polling composition. This consumes one
//! captured sync page, the exact stored prior cursor and protected endpoint.
//! Existing core ordinary/gap projection is reused in original room order.
//! No partial output or external content getter; the private complete-page
//! consumer must commit and prove all selected effects before progress.
use super::matrix_transport::{
    self, ExistingMatrixReadConfig, MatrixGapHttpClient, MatrixSyncTimeline,
};
use super::{
    fetch_pinned_response, CapturedMatrixSync, MatrixGapRunner, MatrixHttpError, MatrixHttpRequest,
    MatrixHttpResponse, PinnedResolver, PrivateMatrixSyncError,
};
use serde_json::{json, Value};
use std::time::{Duration, Instant};
use userio_core::matrix_bound_gap::{
    project_existing_matrix_room, read_bound_room_gap, BoundGapReadError, ExistingGapClock,
    ExistingMatrixRoomGapClient, ExistingRoomGap, FixedGapRead,
};

#[derive(Debug)]
enum ScopedGapError {
    Proof(PrivateMatrixSyncError),
    Provider(MatrixHttpError),
    Deadline,
}
#[derive(Debug)]
pub(crate) enum PrivateMatrixPollError {
    Proof(PrivateMatrixSyncError),
    InvalidProjection,
    MissingHistoryToken,
    ScopeMismatch,
    Gap(BoundGapReadError<ScopedGapError>),
}
const GAP_SECONDS: u64 = 45;
fn remaining_time(started: Instant) -> Duration {
    Duration::from_secs(GAP_SECONDS).saturating_sub(started.elapsed())
}
struct MonotonicGapClock(Instant);
impl ExistingGapClock for MonotonicGapClock {
    fn remaining_seconds(&mut self) -> Option<f64> {
        Some(remaining_time(self.0).as_secs_f64())
    }
}
struct PinnedOrdinaryGapRunner {
    homeserver: String,
    encoded_room: String,
    resolver: PinnedResolver,
    started: Instant,
}
impl MatrixGapRunner for PinnedOrdinaryGapRunner {
    fn fetch(
        &mut self,
        req: &MatrixHttpRequest,
        token: &str,
    ) -> Result<MatrixHttpResponse, MatrixHttpError> {
        let prefix = format!(
            "{}/_matrix/client/v3/rooms/{}/messages?from=",
            self.homeserver, self.encoded_room
        );
        // Existing typed client owns every fixed query field. A different
        // host/path or unsupported timeout can never use this pinned runner.
        if !req.url.starts_with(&prefix)
            || req.timeout < Duration::from_millis(100)
            || req.timeout > Duration::from_secs(10)
        {
            return Err(MatrixHttpError::ScopeMismatch);
        }
        let remaining = remaining_time(self.started);
        if remaining.is_zero() {
            return Err(MatrixHttpError::Transport);
        }
        let timeout = req.timeout.min(remaining.max(Duration::from_millis(100)));
        fetch_pinned_response(
            &self.resolver,
            &MatrixHttpRequest {
                url: req.url.clone(),
                timeout,
            },
            token,
        )
    }
}
struct ScopedGapClient<'a> {
    typed: MatrixGapHttpClient,
    check: &'a dyn Fn() -> Result<(), PrivateMatrixSyncError>,
    started: Instant,
}
impl ExistingMatrixRoomGapClient for ScopedGapClient<'_> {
    type Error = ScopedGapError;
    fn admitted_gap(&self) -> Option<&ExistingRoomGap> {
        self.typed.admitted_gap()
    }
    fn ordinary_gap_page(&mut self, request: &FixedGapRead) -> Result<Value, Self::Error> {
        (self.check)().map_err(ScopedGapError::Proof)?;
        if remaining_time(self.started).is_zero() {
            return Err(ScopedGapError::Deadline);
        }
        let page = self
            .typed
            .ordinary_gap_page(request)
            .map_err(ScopedGapError::Provider)?;
        (self.check)().map_err(ScopedGapError::Proof)?;
        Ok(page)
    }
}
struct Projection {
    rows: Vec<Value>,
    consumed: usize,
    gap_calls: usize,
}
// No admission or effect is generated here. The real caller below supplies
// the exact receipt-owned timeline and one scoped existing gap reader.
fn project_room_sequence(
    timelines: &[MatrixSyncTimeline],
    own: &str,
    include_own: bool,
    prior: &str,
    limit: usize,
    mut gap: impl FnMut(&MatrixSyncTimeline, usize, &mut usize) -> Result<Value, PrivateMatrixPollError>,
) -> Result<Projection, PrivateMatrixPollError> {
    let mut consumed = 0usize;
    let mut output = Vec::new();
    let mut shared_calls = 0usize;
    for room in timelines {
        if room.room_id.is_empty() {
            return Err(PrivateMatrixPollError::ScopeMismatch);
        }
        let remaining_limit = limit
            .checked_sub(consumed)
            .ok_or(PrivateMatrixPollError::InvalidProjection)?;
        // The connected legacy worker passes cursor or "". A limited
        // initial snapshot imports the recent ordinary timeline only; a
        // known subsequent cursor must bridge the exact provider gap.
        let result = if room.limited && !prior.is_empty() {
            if room.prev_batch.as_deref().is_none_or(str::is_empty) {
                return Err(PrivateMatrixPollError::MissingHistoryToken);
            }
            gap(room, remaining_limit, &mut shared_calls)?
        } else {
            let events = room
                .events
                .iter()
                .filter(|row| !row.is_null())
                .cloned()
                .collect::<Vec<_>>();
            project_existing_matrix_room(
                &json!({"room_id":room.room_id,"events":events,"own_sender":own,
                "include_own":include_own,"limit":remaining_limit}),
            )
            .map_err(|_| PrivateMatrixPollError::InvalidProjection)?
        };
        let Some(n) = result
            .get("consumed")
            .and_then(Value::as_u64)
            .and_then(|n| usize::try_from(n).ok())
        else {
            return Err(PrivateMatrixPollError::InvalidProjection);
        };
        let rows = result
            .get("messages")
            .and_then(Value::as_array)
            .ok_or(PrivateMatrixPollError::InvalidProjection)?;
        if result.get("error").is_some() || n > remaining_limit || rows.len() > n {
            return Err(PrivateMatrixPollError::InvalidProjection);
        }
        consumed += n;
        output.extend(rows.iter().cloned());
    }
    Ok(Projection {
        rows: output,
        consumed,
        gap_calls: shared_calls,
    })
}
impl CapturedMatrixSync<'_, '_, '_, '_, '_, '_> {
    fn read_receipt_room_gap(
        &self,
        room: &MatrixSyncTimeline,
        remaining_limit: usize,
        shared_calls: &mut usize,
    ) -> Result<Value, PrivateMatrixPollError> {
        self.recheck().map_err(PrivateMatrixPollError::Proof)?;
        if !room.limited
            || !self
                .response
                .timelines
                .iter()
                .any(|current| std::ptr::eq(current, room))
        {
            return Err(PrivateMatrixPollError::ScopeMismatch);
        }
        let endpoint = self.binding.endpoint;
        let reader = endpoint.reader;
        let prior = reader
            .scope
            .prior_sync
            .as_ref()
            .filter(|s| !s.is_empty())
            .ok_or(PrivateMatrixPollError::MissingHistoryToken)?;
        let admitted = ExistingRoomGap {
            account_ref: reader.row.account_id.clone(),
            room_id: room.room_id.clone(),
            peer_id: room.room_id.clone(),
            own_sender: reader.own_user.clone(),
            include_own: reader.include_own,
            start: room.prev_batch.clone(),
            prior_sync_bound: prior.clone(),
            remaining_limit,
            timeline_slots: room.events.clone(),
        };
        let config = ExistingMatrixReadConfig {
            homeserver: reader.config.homeserver.clone(),
            token: reader.config.token.clone(),
        };
        let runner = PinnedOrdinaryGapRunner {
            homeserver: reader.config.homeserver.clone(),
            encoded_room: matrix_transport::encode(&room.room_id, false),
            resolver: PinnedResolver {
                netloc: format!("{}:443", endpoint.host),
                addresses: endpoint.addresses.clone(),
            },
            started: self.gap_started,
        };
        let typed = MatrixGapHttpClient::with_runner(config, admitted, Box::new(runner))
            .map_err(|_| PrivateMatrixPollError::ScopeMismatch)?;
        let check = || self.recheck();
        let mut client = ScopedGapClient {
            typed,
            check: &check,
            started: self.gap_started,
        };
        let mut clock = MonotonicGapClock(self.gap_started);
        let value = read_bound_room_gap(Some(&mut client), Some(&mut clock), shared_calls)
            .map_err(PrivateMatrixPollError::Gap)?;
        self.recheck().map_err(PrivateMatrixPollError::Proof)?;
        Ok(value)
    }
}
pub(crate) struct ProjectedMatrixPollPage<'read, 'a, 'endpoint, 'r, 'owner, 'store> {
    captured: CapturedMatrixSync<'read, 'a, 'endpoint, 'r, 'owner, 'store>,
    projection: Projection,
}
impl<'read, 'a, 'endpoint, 'r, 'owner, 'store>
    CapturedMatrixSync<'read, 'a, 'endpoint, 'r, 'owner, 'store>
{
    // Consuming the sync receipt prevents repeating an uncertain gap page
    // through this source; errors drop all partial projections.
    pub(crate) fn compose_private_poll_page(
        self,
    ) -> Result<
        ProjectedMatrixPollPage<'read, 'a, 'endpoint, 'r, 'owner, 'store>,
        PrivateMatrixPollError,
    > {
        self.recheck().map_err(PrivateMatrixPollError::Proof)?;
        let reader = self.binding.endpoint.reader;
        if reader.scope.room_ids.as_slice() != ["*"] || !reader.include_own || reader.limit != 1000
        {
            return Err(PrivateMatrixPollError::ScopeMismatch);
        }
        let prior = reader
            .scope
            .prior_sync
            .as_deref()
            .ok_or(PrivateMatrixPollError::ScopeMismatch)?;
        let projection = project_room_sequence(
            &self.response.timelines,
            &reader.own_user,
            reader.include_own,
            prior,
            1000,
            |room, remaining, calls| self.read_receipt_room_gap(room, remaining, calls),
        )?;
        self.recheck().map_err(PrivateMatrixPollError::Proof)?;
        Ok(ProjectedMatrixPollPage {
            captured: self,
            projection,
        })
    }
}
#[path = "configured_matrix_poll_ingress.rs"]
mod ingress;

#[cfg(test)]
mod tests {
    use super::*;
    fn event(id: &str) -> Value {
        json!({"event_id":id,"sender":"@other:fixture.invalid","timestamp_ms":1000,
            "timestamp_invalid":false,"kind":"text","body":"fictional","original":null})
    }
    #[test]
    fn exact_order_consumed_and_missing_history_fixture() {
        let rooms = [
            MatrixSyncTimeline {
                room_id: "!ordinary:fixture.invalid".into(),
                limited: false,
                prev_batch: None,
                events: vec![event("$first")],
            },
            MatrixSyncTimeline {
                room_id: "!limited:fixture.invalid".into(),
                limited: true,
                prev_batch: Some("history".into()),
                events: vec![event("$new")],
            },
        ];
        let result = project_room_sequence(
            &rooms,
            "@own:fixture.invalid",
            true,
            "prior",
            5,
            |room, remaining, calls| {
                assert_eq!(room.room_id, "!limited:fixture.invalid");
                assert_eq!(remaining, 4);
                assert_eq!(*calls, 0);
                *calls += 1;
                project_existing_matrix_room(
                    &json!({"room_id":room.room_id,"events":[event("$old"),event("$new")],
                "own_sender":"@own:fixture.invalid","include_own":true,"limit":remaining}),
                )
                .map_err(|_| PrivateMatrixPollError::InvalidProjection)
            },
        )
        .unwrap();
        assert_eq!(result.consumed, 3);
        assert_eq!(result.gap_calls, 1);
        assert_eq!(
            result
                .rows
                .iter()
                .map(|row| row["event_id"].as_str().unwrap())
                .collect::<Vec<_>>(),
            ["$first", "$old", "$new"]
        );
        let missing = [MatrixSyncTimeline {
            room_id: "!limited:fixture.invalid".into(),
            limited: true,
            prev_batch: None,
            events: vec![event("$new")],
        }];
        let initial =
            project_room_sequence(&missing, "@own:fixture.invalid", true, "", 5, |_, _, _| {
                panic!("initial limited snapshot must not request gap")
            })
            .unwrap();
        assert_eq!(initial.consumed, 1);
        assert_eq!(initial.gap_calls, 0);
        assert_eq!(initial.rows[0]["event_id"], "$new");
        assert!(matches!(
            project_room_sequence(
                &missing,
                "@own:fixture.invalid",
                true,
                "prior",
                5,
                |_, _, _| panic!("missing history requested")
            ),
            Err(PrivateMatrixPollError::MissingHistoryToken)
        ));
        assert!(matches!(
            project_room_sequence(
                &rooms,
                "@own:fixture.invalid",
                true,
                "prior",
                0,
                |_, _, _| panic!("over budget requested")
            ),
            Err(PrivateMatrixPollError::InvalidProjection)
        ));
    }
    #[test]
    fn actual_typed_gap_fake_runner_same_room_budget_and_proof_refusal() {
        use std::{
            cell::{Cell, RefCell},
            rc::Rc,
        };
        struct Fake(Rc<RefCell<Vec<String>>>);
        impl MatrixGapRunner for Fake {
            fn fetch(
                &mut self,
                req: &MatrixHttpRequest,
                token: &str,
            ) -> Result<MatrixHttpResponse, MatrixHttpError> {
                assert_eq!(token, "fictional-token");
                self.0.borrow_mut().push(req.url.clone());
                let body = serde_json::to_vec(&json!({"chunk":[{
                    "event_id":"$old","sender":"@other:fixture.invalid","type":"m.room.message",
                    "origin_server_ts":1000,"content":{"msgtype":"m.text","body":"fictional"}
                }],"end":"prior"}))
                .unwrap();
                Ok(MatrixHttpResponse { status: 200, body })
            }
        }
        let trace = Rc::new(RefCell::new(Vec::new()));
        let admitted = ExistingRoomGap {
            account_ref: "fictional-account".into(),
            room_id: "!room:fixture.invalid".into(),
            peer_id: "!room:fixture.invalid".into(),
            own_sender: "@own:fixture.invalid".into(),
            include_own: true,
            start: Some("history".into()),
            prior_sync_bound: "prior".into(),
            remaining_limit: 4,
            timeline_slots: vec![event("$new")],
        };
        let build = || {
            MatrixGapHttpClient::with_runner(
                ExistingMatrixReadConfig {
                    homeserver: "https://fixture.invalid".into(),
                    token: "fictional-token".into(),
                },
                admitted.clone(),
                Box::new(Fake(trace.clone())),
            )
            .ok()
            .unwrap()
        };
        let checks = Cell::new(0);
        let check = || {
            checks.set(checks.get() + 1);
            Ok(())
        };
        let started = Instant::now();
        let mut clock = MonotonicGapClock(started);
        let mut client = ScopedGapClient {
            typed: build(),
            check: &check,
            started,
        };
        let mut shared_calls = 0;
        let value =
            read_bound_room_gap(Some(&mut client), Some(&mut clock), &mut shared_calls).unwrap();
        assert_eq!(shared_calls, 1);
        assert_eq!(checks.get(), 2);
        assert_eq!(value["consumed"], 2);
        assert_eq!(value["messages"][0]["event_id"], "$old");
        assert_eq!(value["messages"][1]["event_id"], "$new");
        assert!(trace.borrow()[0].starts_with("https://fixture.invalid/_matrix/client/v3/rooms/%21room%3Afixture.invalid/messages?from=history&to=prior&dir=b&limit=4&filter="));
        let reject = || Err(PrivateMatrixSyncError::Proof(super::super::Error::Changed));
        let mut denied = ScopedGapClient {
            typed: build(),
            check: &reject,
            started,
        };
        let mut clock = MonotonicGapClock(started);
        assert!(
            read_bound_room_gap(Some(&mut denied), Some(&mut clock), &mut shared_calls).is_err()
        );
        assert_eq!(trace.borrow().len(), 1); // stale proof did not call provider
    }
}
