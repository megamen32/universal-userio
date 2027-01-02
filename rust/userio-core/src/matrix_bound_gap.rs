//! Fixed native Matrix room gap read over the existing authorized client.
//! No session, URL, credentials, new event subscriptions, read acknowledge,
//! cursor commit or provider write. The runtime must supply actual admitted
//! same-room decoded timeline and per-poll clock/budget.
use crate::matrix_adapter_core::{Gap, GapError, GapPage};
use serde_json::{json, Value};

#[derive(Clone, Debug, PartialEq)]
pub struct ExistingRoomGap {
    pub account_ref: String,
    pub room_id: String,
    pub peer_id: String,
    pub own_sender: String,
    pub include_own: bool,
    pub start: Option<String>,
    pub prior_sync_bound: String,
    pub remaining_limit: usize,
    /// Existing selected timeline, normalized to matrix.project_room event
    /// DTOs. Null marks a skipped non-dict raw slot; no raw provider access.
    pub timeline_slots: Vec<Value>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct FixedGapRead {
    room_id: String,
    from: String,
    to: String,
    limit: usize,
    timeout_seconds: f64,
}
impl FixedGapRead {
    pub fn room_id(&self) -> &str {
        &self.room_id
    }
    pub fn from(&self) -> &str {
        &self.from
    }
    pub fn to(&self) -> &str {
        &self.to
    }
    pub fn limit(&self) -> usize {
        self.limit
    }
    pub fn direction(&self) -> &'static str {
        "b"
    }
    pub fn filter_event_type(&self) -> &'static str {
        "m.room.message"
    }
    pub fn timeout_seconds(&self) -> f64 {
        self.timeout_seconds
    }
}

/// Implement atop the explicitly admitted same-account/room/peer client and
/// original sync receipt. Page is already decoded to the ordinary message
/// projection DTO with one slot per raw event (null for a non-dict raw slot).
/// Cursor ownership remains with the admitted receipt, never caller JSON.
pub trait ExistingMatrixRoomGapClient {
    type Error;
    fn admitted_gap(&self) -> Option<&ExistingRoomGap>;
    fn ordinary_gap_page(&mut self, request: &FixedGapRead) -> Result<Value, Self::Error>;
}

/// Existing caller supplies its per-poll monotonic deadline. No default
/// clock/marker or system time lookup in the native adapter.
pub trait ExistingGapClock {
    fn remaining_seconds(&mut self) -> Option<f64>;
}

#[derive(Debug, PartialEq)]
pub enum BoundGapReadError<E> {
    Unbound,
    ScopeMismatch,
    ClockUnavailable,
    MissingHistoryToken,
    CatchUpBudget,
    HistoryBatchLimit,
    UnexpectedPage,
    Transport(E),
    InvalidPage,
    InvalidProjection,
    ProjectionBatchLimit,
    InvalidTimestamp,
    InvalidContent,
}

fn gap_error<E>(error: GapError) -> BoundGapReadError<E> {
    match error {
        GapError::MissingStart => BoundGapReadError::MissingHistoryToken,
        GapError::CatchUpBudget => BoundGapReadError::CatchUpBudget,
        GapError::HistoryBatchLimit => BoundGapReadError::HistoryBatchLimit,
        GapError::UnexpectedPage => BoundGapReadError::UnexpectedPage,
    }
}
fn check_scope<C: ExistingMatrixRoomGapClient>(
    client: &C,
    expected: &ExistingRoomGap,
) -> Result<(), BoundGapReadError<C::Error>> {
    match client.admitted_gap() {
        None => Err(BoundGapReadError::Unbound),
        Some(current) if current != expected => Err(BoundGapReadError::ScopeMismatch),
        Some(_) => Ok(()),
    }
}
fn remaining<E>(clock: &mut dyn ExistingGapClock) -> Result<f64, BoundGapReadError<E>> {
    clock
        .remaining_seconds()
        .filter(|v| v.is_finite())
        .ok_or(BoundGapReadError::ClockUnavailable)
}

/// Traverse the existing limited-timeline gap, retaining one slot per
/// event in oldest-first order. The selected client owns decoding; this is
/// also used by the existing host poll reader with its raw provider slots.
/// No partial output, projection or cursor commit occurs on error.
pub fn read_bound_room_gap_events<C: ExistingMatrixRoomGapClient>(
    client: Option<&mut C>,
    clock: Option<&mut dyn ExistingGapClock>,
    shared_calls: &mut usize,
) -> Result<Vec<Value>, BoundGapReadError<C::Error>> {
    let client = client.ok_or(BoundGapReadError::Unbound)?;
    let admitted = client
        .admitted_gap()
        .cloned()
        .ok_or(BoundGapReadError::Unbound)?;
    read_bound_room_gap_events_for(client, &admitted, clock, shared_calls)
}

fn read_bound_room_gap_events_for<C: ExistingMatrixRoomGapClient>(
    client: &mut C,
    admitted: &ExistingRoomGap,
    clock: Option<&mut dyn ExistingGapClock>,
    shared_calls: &mut usize,
) -> Result<Vec<Value>, BoundGapReadError<C::Error>> {
    if admitted.account_ref.is_empty()
        || admitted.room_id.is_empty()
        || admitted.peer_id.is_empty()
        || admitted.own_sender.is_empty()
        || admitted.prior_sync_bound.is_empty()
    {
        return Err(BoundGapReadError::Unbound);
    }
    let clock = clock.ok_or(BoundGapReadError::ClockUnavailable)?;
    let mut gap = Gap::begin(
        admitted.start.as_deref(),
        &admitted.prior_sync_bound,
        admitted.remaining_limit,
    )
    .map_err(gap_error)?;
    while !gap.is_complete() {
        check_scope(client, admitted)?;
        let before_deadline = remaining(clock)? > 0.;
        let request = gap
            .request(shared_calls, before_deadline)
            .map_err(gap_error)?
            .ok_or(BoundGapReadError::UnexpectedPage)?;
        let fixed = FixedGapRead {
            room_id: admitted.room_id.clone(),
            from: request.from.to_owned(),
            to: request.to.to_owned(),
            limit: request.limit,
            timeout_seconds: remaining(clock)?.clamp(0.1, 10.),
        };
        check_scope(client, admitted)?;
        let page = client
            .ordinary_gap_page(&fixed)
            .map_err(BoundGapReadError::Transport)?;
        let chunk = page
            .get("chunk")
            .and_then(Value::as_array)
            .ok_or(BoundGapReadError::InvalidPage)?;
        let end = match page.get("end") {
            None | Some(Value::Null) => None,
            Some(Value::String(end)) => Some(end.as_str()),
            _ => return Err(BoundGapReadError::InvalidPage),
        };
        // Raw omitted slots still count toward the original gap batch cap.
        gap.accept(GapPage {
            chunk: chunk.clone(),
            end,
        })
        .map_err(gap_error)?;
    }
    check_scope(client, admitted)?;
    gap.finish().map_err(gap_error)
}

/// Gap plus ordinary room projection for clients supplying decoded DTOs.
pub fn read_bound_room_gap<C: ExistingMatrixRoomGapClient>(
    client: Option<&mut C>,
    clock: Option<&mut dyn ExistingGapClock>,
    shared_calls: &mut usize,
) -> Result<Value, BoundGapReadError<C::Error>> {
    let client = client.ok_or(BoundGapReadError::Unbound)?;
    let admitted = client
        .admitted_gap()
        .cloned()
        .ok_or(BoundGapReadError::Unbound)?;
    let mut events = read_bound_room_gap_events_for(client, &admitted, clock, shared_calls)?;
    check_scope(client, &admitted)?;
    events.extend(admitted.timeline_slots.clone());
    events.retain(|row| !row.is_null());
    let result = crate::matrix_yandex_adapter_commands::matrix_project_room(&json!({
        "room_id":admitted.room_id,"events":events,"own_sender":admitted.own_sender,
        "include_own":admitted.include_own,"limit":admitted.remaining_limit
    }))
    .map_err(|_| BoundGapReadError::InvalidProjection)?;
    match result.get("error").and_then(Value::as_str) {
        Some("batch_limit") => Err(BoundGapReadError::ProjectionBatchLimit),
        Some("invalid_timestamp") => Err(BoundGapReadError::InvalidTimestamp),
        Some("invalid_content") => Err(BoundGapReadError::InvalidContent),
        Some(_) => Err(BoundGapReadError::InvalidProjection),
        None => Ok(result),
    }
}

/// Pure existing ordinary-room projection. The effect caller retains the
/// actual same-room sync receipt, current account and consumed budget.
pub fn project_existing_matrix_room(input: &Value) -> Result<Value, &'static str> {
    crate::matrix_yandex_adapter_commands::matrix_project_room(input)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{cell::Cell, collections::VecDeque};
    struct Clock(f64);
    impl ExistingGapClock for Clock {
        fn remaining_seconds(&mut self) -> Option<f64> {
            Some(self.0)
        }
    }
    struct Fake {
        admitted: Option<ExistingRoomGap>,
        rebound: Option<ExistingRoomGap>,
        checks: Cell<usize>,
        pages: VecDeque<Result<Value, &'static str>>,
        calls: Vec<FixedGapRead>,
    }
    impl ExistingMatrixRoomGapClient for Fake {
        type Error = &'static str;
        fn admitted_gap(&self) -> Option<&ExistingRoomGap> {
            let c = self.checks.get();
            self.checks.set(c + 1);
            if c > 0 && self.rebound.is_some() {
                self.rebound.as_ref()
            } else {
                self.admitted.as_ref()
            }
        }
        fn ordinary_gap_page(&mut self, r: &FixedGapRead) -> Result<Value, Self::Error> {
            self.calls.push(r.clone());
            self.pages
                .pop_front()
                .unwrap_or(Err("fixture missing page"))
        }
    }
    fn text(id: &str, body: &str) -> Value {
        json!({"event_id":id,"sender":"fixture-sender","timestamp_ms":1000,
            "timestamp_invalid":false,"kind":"text","body":body,"original":null})
    }
    fn admission() -> ExistingRoomGap {
        ExistingRoomGap {
            account_ref: "fixture-account".into(),
            room_id: "fixture-room".into(),
            peer_id: "fixture-peer".into(),
            own_sender: "fixture-own".into(),
            include_own: false,
            start: Some("start".into()),
            prior_sync_bound: "previous".into(),
            remaining_limit: 4,
            timeline_slots: vec![text("three", "three")],
        }
    }
    fn fixture(pages: Vec<Result<Value, &'static str>>) -> Fake {
        Fake {
            admitted: Some(admission()),
            rebound: None,
            checks: Cell::new(0),
            pages: pages.into(),
            calls: vec![],
        }
    }
    #[test]
    fn native_gap_owns_dynamic_markers_and_reuses_room_projection() {
        let mut f = fixture(vec![
            Ok(json!({"chunk":[text("two","two")],"end":"middle"})),
            Ok(json!({"chunk":[],"end":"first"})),
            Ok(json!({"chunk":[text("one","one")],"end":"previous"})),
        ]);
        let mut calls = 0;
        let got = read_bound_room_gap(Some(&mut f), Some(&mut Clock(45.)), &mut calls).unwrap();
        assert_eq!(calls, 3);
        assert_eq!(
            f.calls.iter().map(|r| r.from()).collect::<Vec<_>>(),
            vec!["start", "middle", "first"]
        );
        for request in &f.calls {
            assert_eq!(
                (
                    request.room_id(),
                    request.to(),
                    request.limit(),
                    request.direction(),
                    request.filter_event_type(),
                    request.timeout_seconds()
                ),
                ("fixture-room", "previous", 4, "b", "m.room.message", 10.)
            );
        }
        assert_eq!(got["consumed"], 3);
        assert_eq!(
            got["messages"]
                .as_array()
                .unwrap()
                .iter()
                .map(|r| r["body"].as_str().unwrap())
                .collect::<Vec<_>>(),
            vec!["one", "two", "three"]
        );
        assert!(got.get("next_batch").is_none());
    }
    #[test]
    fn foreign_rebound_scope_and_unbound_inputs_make_zero_effects() {
        let mut f = fixture(vec![]);
        f.rebound = Some(ExistingRoomGap {
            account_ref: "foreign-fixture".into(),
            ..admission()
        });
        let mut calls = 0;
        assert_eq!(
            read_bound_room_gap(Some(&mut f), Some(&mut Clock(45.)), &mut calls),
            Err(BoundGapReadError::ScopeMismatch)
        );
        assert!(f.calls.is_empty() && calls == 0);
        let mut f = fixture(vec![]);
        assert_eq!(
            read_bound_room_gap(Some(&mut f), None, &mut calls),
            Err(BoundGapReadError::ClockUnavailable)
        );
        assert_eq!(
            read_bound_room_gap::<Fake>(None, Some(&mut Clock(45.)), &mut calls),
            Err(BoundGapReadError::Unbound)
        );
        assert!(f.calls.is_empty());
    }
    #[test]
    fn malformed_page_budget_and_transport_fail_without_partial_projection() {
        let mut calls = 0;
        let mut f = fixture(vec![Ok(json!({"chunk":[],"end":"start"}))]);
        assert_eq!(
            read_bound_room_gap(Some(&mut f), Some(&mut Clock(45.)), &mut calls),
            Err(BoundGapReadError::CatchUpBudget)
        );
        assert_eq!(f.calls.len(), 1);
        let mut f = fixture(vec![Ok(json!({"chunk":"broken"}))]);
        assert_eq!(
            read_bound_room_gap(Some(&mut f), Some(&mut Clock(45.)), &mut calls),
            Err(BoundGapReadError::InvalidPage)
        );
        assert_eq!(f.calls.len(), 1);
        let mut f = fixture(vec![Err("fixture offline")]);
        assert_eq!(
            read_bound_room_gap(Some(&mut f), Some(&mut Clock(45.)), &mut calls),
            Err(BoundGapReadError::Transport("fixture offline"))
        );
        assert_eq!(f.calls.len(), 1);
        let mut f = fixture(vec![Ok(
            json!({"chunk":[null,text("one","one")],"end":"previous"}),
        )]);
        f.admitted.as_mut().unwrap().remaining_limit = 1;
        assert_eq!(
            read_bound_room_gap(Some(&mut f), Some(&mut Clock(45.)), &mut calls),
            Err(BoundGapReadError::HistoryBatchLimit)
        );
        let mut f = fixture(vec![]);
        calls = 64;
        assert_eq!(
            read_bound_room_gap(Some(&mut f), Some(&mut Clock(45.)), &mut calls),
            Err(BoundGapReadError::CatchUpBudget)
        );
        assert!(f.calls.is_empty());
    }
}
