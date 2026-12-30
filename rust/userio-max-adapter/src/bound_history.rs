//! Concrete fixed ordinary-history adapter over an already authorized,
//! peer-bound MAX read client. No wire protocol, session setup, credentials,
//! network constructor, arbitrary operation or provider write.
use crate::{read_chat, read_message, truthy, ReadError, ReadTransport};
use serde_json::Value;

/// Supplied only by the existing admitted client. Own sender identity is the
/// already established display context, not a read permission or token.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ExistingHistoryScope {
    /// Existing admitted registry coordinate; used only for rebind checks.
    pub account_ref: String,
    pub peer: String,
    pub own_sender: String,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct FixedHistoryRead {
    peer: String,
    backward: i64,
}

impl FixedHistoryRead {
    pub fn peer(&self) -> &str {
        &self.peer
    }
    pub fn backward(&self) -> i64 {
        self.backward
    }
    pub fn forward(&self) -> i64 {
        0
    }
    /// Existing client owns its current marker/clock with this absent bound.
    /// No marker is fabricated from response or caller input here.
    pub fn before(&self) -> Option<i64> {
        None
    }
}

pub trait ExistingMaxHistoryClient {
    type Error;
    fn admitted_history_scope(&self) -> Option<&ExistingHistoryScope>;
    /// One existing ordinary history read, decoded response envelope.
    /// Implementations use only their current authenticated bound client.
    fn ordinary_history(&mut self, request: &FixedHistoryRead) -> Result<Value, Self::Error>;
}

#[derive(Debug, PartialEq, Eq)]
pub enum BoundHistoryError<E> {
    Unbound,
    ScopeMismatch,
    Transport(E),
    InvalidPayload,
}

pub struct MaxBoundHistory<'a, C> {
    client: &'a mut C,
    scope: ExistingHistoryScope,
}

impl<'a, C: ExistingMaxHistoryClient> MaxBoundHistory<'a, C> {
    pub fn from_existing(client: Option<&'a mut C>) -> Option<Self> {
        let client = client?;
        let scope = client.admitted_history_scope()?.clone();
        if scope.account_ref.is_empty() || scope.peer.is_empty() {
            return None;
        }
        Some(Self { client, scope })
    }
}

/// Match existing MaxClient.history's payload-or-empty behavior, including
/// absent/non-list messages. A truthy non-object response is malformed, not
/// an invented successful empty history.
fn rows_from_payload<E>(payload: Value) -> Result<Vec<Value>, BoundHistoryError<E>> {
    if !truthy(&payload) {
        return Ok(Vec::new());
    }
    let object = payload
        .as_object()
        .ok_or(BoundHistoryError::InvalidPayload)?;
    Ok(object
        .get("messages")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default())
}

impl<C: ExistingMaxHistoryClient> ReadTransport for MaxBoundHistory<'_, C> {
    type Error = BoundHistoryError<C::Error>;
    fn history(&mut self, peer: &str, backward: i64) -> Result<Vec<Value>, Self::Error> {
        // Recheck the existing bound peer and display identity before the
        // effect. Neither the requested peer nor response creates authority.
        if peer != self.scope.peer.as_str() {
            return Err(BoundHistoryError::ScopeMismatch);
        }
        match self.client.admitted_history_scope() {
            None => return Err(BoundHistoryError::Unbound),
            Some(current) if current != &self.scope => {
                return Err(BoundHistoryError::ScopeMismatch)
            }
            Some(_) => {}
        }
        let request = FixedHistoryRead {
            peer: self.scope.peer.clone(),
            backward: backward.clamp(1, 100),
        };
        let payload = self
            .client
            .ordinary_history(&request)
            .map_err(BoundHistoryError::Transport)?;
        rows_from_payload(payload)
    }
}

/// Native SDK entrypoints use the already bound peer/own sender only. The
/// existing read adapter retains limit/slice/reference order semantics.
pub fn read_bound_chat<C: ExistingMaxHistoryClient>(
    client: Option<&mut C>,
    limit: Option<i64>,
) -> Result<Vec<Value>, ReadError<BoundHistoryError<C::Error>>> {
    let mut adapter = MaxBoundHistory::from_existing(client)
        .ok_or(ReadError::Transport(BoundHistoryError::Unbound))?;
    let scope = adapter.scope.clone();
    read_chat(&mut adapter, &scope.peer, limit, &scope.own_sender)
}

pub fn read_bound_message<C: ExistingMaxHistoryClient>(
    client: Option<&mut C>,
    id: u64,
) -> Result<Option<Value>, ReadError<BoundHistoryError<C::Error>>> {
    let mut adapter = MaxBoundHistory::from_existing(client)
        .ok_or(ReadError::Transport(BoundHistoryError::Unbound))?;
    let scope = adapter.scope.clone();
    read_message(&mut adapter, &scope.peer, id, &scope.own_sender)
}
