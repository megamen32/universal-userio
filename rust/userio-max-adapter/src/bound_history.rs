//! Concrete fixed ordinary-history adapter over an already authorized,
//! peer-bound MAX read client. No wire protocol, session setup, credentials,
//! network constructor, arbitrary operation or provider write.
use crate::{read_chat, read_message, truthy, ReadError, ReadTransport};
use serde_json::Value;
#[path = "messenger_history_page.rs"]
mod messenger_history_page;
#[path = "messenger_history_projection.rs"]
mod messenger_history_projection;
use messenger_history_page::RefreshPagePlan;
pub use messenger_history_page::{RawMaxRefreshPage, RefreshPageError};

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
    before: Option<i64>,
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
    /// SDK reads retain the absent bound. Interactive continuation uses
    /// only the exact cursor verified against the admitted read scope.
    pub fn before(&self) -> Option<i64> {
        self.before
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

    fn read_fixed(
        &mut self,
        peer: &str,
        backward: i64,
        before: Option<i64>,
    ) -> Result<Vec<Value>, BoundHistoryError<C::Error>> {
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
            before,
        };
        let payload = self
            .client
            .ordinary_history(&request)
            .map_err(BoundHistoryError::Transport)?;
        rows_from_payload(payload)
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
        // Original SDK path preserves the absent timestamp bound.
        self.read_fixed(peer, backward, None)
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

#[derive(Debug, PartialEq, Eq)]
pub enum BoundRefreshError<E> {
    Bound(BoundHistoryError<E>),
    Page(RefreshPageError),
    Projection(ReadError),
}

/// One existing client read for Messenger.history.refresh. The expected
/// scope and conversation are supplied by the already-admitted caller, not
/// the cursor or a public request DTO. Wrong account/provider display
/// identity/peer or rebind is rejected before the existing read. No factory
/// or additional grant is introduced; raw rows still need projection.
pub fn read_bound_messenger_page<C: ExistingMaxHistoryClient>(
    client: Option<&mut C>,
    expected_scope: &ExistingHistoryScope,
    conversation: &str,
    limit: i64,
    cursor: &str,
) -> Result<RawMaxRefreshPage, BoundRefreshError<C::Error>> {
    let mut adapter = MaxBoundHistory::from_existing(client)
        .ok_or(BoundRefreshError::Bound(BoundHistoryError::Unbound))?;
    if &adapter.scope != expected_scope {
        return Err(BoundRefreshError::Bound(BoundHistoryError::ScopeMismatch));
    }
    let plan = RefreshPagePlan::prepare(expected_scope, conversation, limit, cursor)
        .map_err(BoundRefreshError::Page)?;
    let rows = adapter
        .read_fixed(&expected_scope.peer, plan.backward(), plan.before())
        .map_err(BoundRefreshError::Bound)?;
    plan.finish(rows).map_err(BoundRefreshError::Page)
}

/// Ordinary MAX Messenger.history response over the same already-admitted
/// client route. One bounded read, then canonical DTO projection of every
/// selected raw row; failure returns no page or continuation cursor. This
/// does not create connector admission, an account factory or a live route.
pub fn read_bound_messenger_history<C: ExistingMaxHistoryClient>(
    client: Option<&mut C>,
    expected_scope: &ExistingHistoryScope,
    conversation: &str,
    limit: i64,
    cursor: &str,
) -> Result<Value, BoundRefreshError<C::Error>> {
    let page = read_bound_messenger_page(client, expected_scope, conversation, limit, cursor)?;
    messenger_history_projection::project_page(expected_scope, conversation, page)
        .map_err(BoundRefreshError::Projection)
}
