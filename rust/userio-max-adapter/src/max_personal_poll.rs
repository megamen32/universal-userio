//! Actual selected personal MAX catalog/history read via existing OP53/49.
//! Returns one bounded provider observation at a time; no cursor update,
//! message ingestion, mark-read, dispatch, or durable receipt.
use super::{field, map, number, ConnectSocket, MaxSession, SessionError, V};
use crate::catchup_state::{CatchupState, PageObservation, PreviousCursor};
use std::{collections::BTreeSet, time::Instant};
const CATALOG: i16 = 53;
const MAX_CHATS: usize = 100;
const POLL_BUDGET: f64 = 25.0;

pub struct ObservedPersonalPeer {
    pub peer_id: i64,
    pub raw_chat: V,
    pub raw_rows: Vec<V>,
    pub prior_cursor: Option<String>,
    /// Proposal only; receipt and exact cursor CAS remain separately required.
    pub candidate_cursor: Option<i64>,
    pub reached: bool,
}
pub struct PersonalPoll<'a, C: ConnectSocket> {
    session: MaxSession<'a, C>,
    chats: Vec<(i64, V)>,
    index: usize,
    started: Instant,
    failed: bool,
}
pub(crate) fn optional_field<'a>(v: &'a V, name: &str) -> Result<Option<&'a V>, SessionError> {
    let V::Map(entries) = v else {
        return Err(SessionError::Protocol);
    };
    let mut matched = entries
        .iter()
        .filter_map(|(k, v)| matches!(k,V::Text(k) if k==name).then_some(v));
    let selected = matched.next();
    if matched.next().is_some() {
        return Err(SessionError::Protocol);
    }
    Ok(selected)
}
pub(crate) fn timestamp(v: &V) -> Result<i64, SessionError> {
    match optional_field(v, "time")? {
        None | Some(V::Nil) | Some(V::Bool(false)) => Ok(0),
        Some(V::Bool(true)) => Ok(1),
        Some(V::Text(s)) if s.is_empty() => Ok(0),
        Some(V::Float(n)) if n.is_finite() && n.abs() <= ((1u64 << 53) as f64) => {
            Ok(n.trunc() as i64)
        }
        Some(v) => number(v)
            .and_then(|n| i64::try_from(n).ok())
            .ok_or(SessionError::Protocol),
    }
}
fn previous(v: &Option<String>) -> Result<PreviousCursor, SessionError> {
    match v {
        None => Ok(PreviousCursor::Missing),
        Some(v) if v.is_empty() => Ok(PreviousCursor::Present(0)),
        Some(v) => v
            .trim()
            .parse::<i64>()
            .map(PreviousCursor::Present)
            .map_err(|_| SessionError::Configuration),
    }
}
impl<'a, C: ConnectSocket> MaxSession<'a, C> {
    pub fn start_personal_poll(
        mut self,
        mut now_ms: impl FnMut() -> Result<i64, SessionError>,
        verify: &mut impl FnMut() -> Result<(), SessionError>,
    ) -> Result<PersonalPoll<'a, C>, SessionError> {
        let started = Instant::now();
        verify()?;
        self.connect()?;
        verify()?;
        let marker = now_ms()?;
        if marker < 0 {
            return Err(SessionError::Configuration);
        }
        let payload = self.read_once_with_retry_checked(
            CATALOG,
            map(vec![
                ("count", V::Integer(MAX_CHATS as i128)),
                ("marker", V::Integer(i128::from(marker))),
            ]),
            verify,
        )?;
        verify()?;
        let Some(V::Array(chats)) = field(&payload, "chats") else {
            return Err(SessionError::Protocol);
        };
        if chats.len() > MAX_CHATS {
            return Err(SessionError::Protocol);
        }
        let mut seen = BTreeSet::new();
        let mut selected = Vec::with_capacity(chats.len());
        for chat in chats {
            let peer = field(chat, "id")
                .and_then(number)
                .and_then(|v| i64::try_from(v).ok())
                .ok_or(SessionError::Protocol)?;
            if !seen.insert(peer) {
                return Err(SessionError::Protocol);
            }
            selected.push((peer, chat.clone()));
        }
        Ok(PersonalPoll {
            session: self,
            chats: selected,
            index: 0,
            started,
            failed: false,
        })
    }
}
impl<C: ConnectSocket> PersonalPoll<'_, C> {
    pub fn next(
        &mut self,
        mut now_ms: impl FnMut() -> Result<i64, SessionError>,
        verify: &mut impl FnMut() -> Result<(), SessionError>,
        cursor: &mut impl FnMut(i64) -> Result<Option<String>, SessionError>,
    ) -> Result<Option<ObservedPersonalPeer>, SessionError> {
        if self.failed {
            return Err(SessionError::Configuration);
        }
        if self.index >= self.chats.len() || self.started.elapsed().as_secs_f64() > POLL_BUDGET {
            return Ok(None);
        }
        let result = self.observe_peer(&mut now_ms, verify, cursor);
        if result.is_err() {
            self.failed = true;
        }
        result.map(Some)
    }
    fn observe_peer(
        &mut self,
        now_ms: &mut impl FnMut() -> Result<i64, SessionError>,
        verify: &mut impl FnMut() -> Result<(), SessionError>,
        cursor: &mut impl FnMut(i64) -> Result<Option<String>, SessionError>,
    ) -> Result<ObservedPersonalPeer, SessionError> {
        verify()?;
        let (peer, chat) = self.chats[self.index].clone();
        let prior_cursor = cursor(peer)?;
        let prior = previous(&prior_cursor)?;
        let from = now_ms()?;
        if from < 0 {
            return Err(SessionError::Configuration);
        }
        verify()?;
        let mut rows = self.session.history_checked(peer, 100, from, verify)?;
        verify()?;
        let times = rows.iter().map(timestamp).collect::<Result<Vec<_>, _>>()?;
        let mut state = CatchupState::begin(prior, &times).map_err(|_| SessionError::Protocol)?;
        while let Some(hint) = state
            .next(self.started.elapsed().as_secs_f64())
            .map_err(|_| SessionError::Protocol)?
        {
            verify()?;
            let page =
                self.session
                    .history_checked(peer, hint.backward as i64, hint.before, verify)?;
            verify()?;
            let times = page.iter().map(timestamp).collect::<Result<Vec<_>, _>>()?;
            state
                .observe(hint, PageObservation::Timestamps(&times))
                .map_err(|_| SessionError::Protocol)?;
            rows.extend(page);
        }
        let plan = state.plan().map_err(|_| SessionError::Protocol)?;
        // Read exact preference again: no candidate for a changed owner
        // cursor; these are observations, not a cursor write or CAS receipt.
        verify()?;
        if cursor(peer)? != prior_cursor {
            return Err(SessionError::Configuration);
        }
        verify()?;
        let raw_rows = plan
            .ordered_positions
            .into_iter()
            .map(|pos| rows[pos].clone())
            .collect();
        self.index += 1;
        Ok(ObservedPersonalPeer {
            peer_id: peer,
            raw_chat: chat,
            raw_rows,
            prior_cursor,
            candidate_cursor: plan.candidate_cursor,
            reached: plan.reached,
        })
    }
}
