//! Private, unactivated local effect for validated aggregate poll observations.
//! The legacy schema owner installs the empty additive table. No public
//! constructor, provider calls, acknowledgements or
//! connection via ReadStore. The caller must own the real admission and
//! canonical local/provider-message binding; this candidate has no such adapter.
use crate::AdmittedOwner;
use rusqlite::{named_params, Connection, OptionalExtension, Transaction, TransactionBehavior};
use serde_json::{json, Number, Value};
use userio_core::poll_observation::{PollObservation, PollObservationScope};

const CURRENT: &str = "
SELECT m.received_at
FROM messages AS m
JOIN conversations AS c ON c.user_id = m.user_id AND c.id = m.conversation_id
WHERE m.user_id = :user_id AND m.source = :channel AND m.message_id = :message_id
  AND m.conversation_id = :conversation_id AND m.deleted_at IS NULL
  AND c.source = :channel AND c.account_ref = :account_ref AND c.peer_id = :peer_id
";
const EXISTING: &str = "
SELECT conversation_id, account_ref, peer_id, provider_message_id, observed_at
FROM poll_observations_v1
WHERE user_id = :user_id AND channel = :channel AND message_id = :message_id
";
const UPSERT: &str = r#"
INSERT INTO poll_observations_v1 (
    user_id, channel, message_id, conversation_id, account_ref, peer_id,
    provider_message_id, message_at, observed_at, aggregate_json
)
SELECT :user_id, :channel, :message_id, :conversation_id, :account_ref,
       :peer_id, :provider_message_id, :message_at, :observed_at, :aggregate_json
FROM messages AS m
JOIN conversations AS c ON c.user_id = m.user_id AND c.id = m.conversation_id
WHERE m.user_id = :user_id AND m.source = :channel AND m.message_id = :message_id
  AND m.conversation_id = :conversation_id AND m.deleted_at IS NULL
  AND m.received_at = :message_at
  AND c.source = :channel AND c.account_ref = :account_ref AND c.peer_id = :peer_id
ON CONFLICT (user_id, channel, message_id) DO UPDATE SET
    message_at = excluded.message_at,
    observed_at = excluded.observed_at,
    aggregate_json = excluded.aggregate_json
WHERE excluded.observed_at > poll_observations_v1.observed_at
  AND excluded.conversation_id = poll_observations_v1.conversation_id
  AND excluded.account_ref = poll_observations_v1.account_ref
  AND excluded.peer_id = poll_observations_v1.peer_id
  AND excluded.provider_message_id = poll_observations_v1.provider_message_id;
"#;
const READ: &str = r#"
SELECT p.user_id, p.channel, p.message_id, p.conversation_id, p.account_ref,
       p.peer_id, p.provider_message_id, p.message_at, p.observed_at, p.aggregate_json
FROM poll_observations_v1 AS p
JOIN messages AS m ON m.user_id = p.user_id AND m.source = p.channel
  AND m.message_id = p.message_id AND m.conversation_id = p.conversation_id
JOIN conversations AS c ON c.user_id = p.user_id AND c.id = p.conversation_id
WHERE p.user_id = :user_id AND p.channel = :channel AND p.message_id = :message_id
  AND p.conversation_id = :conversation_id AND p.account_ref = :account_ref
  AND p.peer_id = :peer_id AND p.provider_message_id = :provider_message_id
  AND m.deleted_at IS NULL AND m.received_at = p.message_at
  AND c.source = p.channel
  AND c.account_ref = p.account_ref AND c.peer_id = p.peer_id;
"#;

#[derive(Debug)]
enum PollStoreError {
    MissingCanonicalProviderBinding,
    ScopeConflict,
    InvalidTimestamp,
    InvalidStoredObservation,
    Storage(rusqlite::Error),
}

impl From<rusqlite::Error> for PollStoreError {
    fn from(error: rusqlite::Error) -> Self {
        Self::Storage(error)
    }
}

/// A canonical provider binding must be supplied by an already trusted
/// admission adapter, not derived from the observation or arbitrary text.
/// Deliberately no production constructor; only synthetic tests build it.
struct CanonicalProviderBinding<'a> {
    scope: PollObservationScope<'a>,
}

struct BoundObservation<'a, 'b> {
    binding: Option<&'b CanonicalProviderBinding<'a>>,
    observation: &'b PollObservation<'a>,
}

#[derive(Debug, PartialEq, Eq)]
enum ApplyStatus {
    Stored,
    Superseded,
}

struct PollObservationEffect<'a> {
    connection: &'a mut Connection,
}

fn admitted_scope<'a>(
    owner: &AdmittedOwner<'_>,
    binding: Option<&CanonicalProviderBinding<'a>>,
) -> Result<PollObservationScope<'a>, PollStoreError> {
    let scope = binding
        .ok_or(PollStoreError::MissingCanonicalProviderBinding)?
        .scope;
    if scope.user_id != owner.user_id()
        || [
            scope.account_ref,
            scope.channel,
            scope.conversation_id,
            scope.peer_id,
            scope.message_id,
            scope.provider_message_id,
        ]
        .iter()
        .any(|field| field.is_empty())
    {
        return Err(PollStoreError::ScopeConflict);
    }
    Ok(scope)
}

// Match the legacy REAL time representation, but refuse integer JSON times
// outside the exactly representable f64 integer range rather than round them.
fn legacy_time(value: &Number) -> Result<f64, PollStoreError> {
    if value.as_u64().is_some_and(|n| n > (1_u64 << 53)) {
        return Err(PollStoreError::InvalidTimestamp);
    }
    value
        .as_f64()
        .filter(|n| n.is_finite() && *n > 0.0)
        .ok_or(PollStoreError::InvalidTimestamp)
}

impl PollObservationEffect<'_> {
    /// One immediate transaction over all already validated records. Any
    /// absent canonical binding, scope/timestamp disagreement, or SQL error
    /// rolls back the entire batch. Absent polls are never represented here.
    fn apply_page(
        &mut self,
        owner: &AdmittedOwner<'_>,
        items: &[BoundObservation<'_, '_>],
    ) -> Result<Vec<ApplyStatus>, PollStoreError> {
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let mut outcomes = Vec::with_capacity(items.len());
        for item in items {
            let scope = admitted_scope(owner, item.binding)?;
            if item.observation.scope() != scope {
                return Err(PollStoreError::ScopeConflict);
            }
            outcomes.push(apply_one(&tx, scope, item.observation)?);
        }
        tx.commit()?;
        Ok(outcomes)
    }

    /// Scoped stored read. Even a malformed stored aggregate is never
    /// returned raw: reconstruct the typed DTO and return only its projection.
    fn read(
        &self,
        owner: &AdmittedOwner<'_>,
        binding: Option<&CanonicalProviderBinding<'_>>,
    ) -> Result<Option<Value>, PollStoreError> {
        read_poll_record(self.connection, owner, binding)
    }
}

// The same validated read can execute within an existing read snapshot.
fn read_poll_record(
    connection: &Connection,
    owner: &AdmittedOwner<'_>,
    binding: Option<&CanonicalProviderBinding<'_>>,
) -> Result<Option<Value>, PollStoreError> {
    let scope = admitted_scope(owner, binding)?;
    let row: Option<(f64, f64, String)> = connection
        .query_row(
            READ,
            named_params! {
                ":user_id": scope.user_id, ":channel": scope.channel,
                ":message_id": scope.message_id, ":conversation_id": scope.conversation_id,
                ":account_ref": scope.account_ref, ":peer_id": scope.peer_id,
                ":provider_message_id": scope.provider_message_id,
            },
            |r| Ok((r.get(7)?, r.get(8)?, r.get(9)?)),
        )
        .optional()?;
    let Some((message_at, observed_at, raw)) = row else {
        return Ok(None);
    };
    let aggregate: Value =
        serde_json::from_str(&raw).map_err(|_| PollStoreError::InvalidStoredObservation)?;
    let item = json!({
        "source": {
            "channel": scope.channel, "message_id": scope.message_id,
            "conversation_id": scope.conversation_id, "account_ref": scope.account_ref,
            "peer_id": scope.peer_id, "provider_message_id": scope.provider_message_id,
        },
        "at": message_at, "poll": aggregate,
    });
    let observation_time = json!(observed_at);
    let observation = PollObservation::parse(scope, &item, &observation_time)
        .map_err(|_| PollStoreError::InvalidStoredObservation)?
        .ok_or(PollStoreError::InvalidStoredObservation)?;
    Ok(Some(observation.record()))
}

fn apply_one(
    tx: &Transaction<'_>,
    scope: PollObservationScope<'_>,
    observation: &PollObservation<'_>,
) -> Result<ApplyStatus, PollStoreError> {
    let message_at = legacy_time(observation.message_at())?;
    let observed_at = legacy_time(observation.observed_at())?;
    let current: Option<f64> = tx
        .query_row(
            CURRENT,
            named_params! {
                ":user_id": scope.user_id, ":channel": scope.channel,
                ":message_id": scope.message_id, ":conversation_id": scope.conversation_id,
                ":account_ref": scope.account_ref, ":peer_id": scope.peer_id,
            },
            |r| r.get(0),
        )
        .optional()?;
    if current != Some(message_at) {
        return Err(PollStoreError::ScopeConflict);
    }

    let existing: Option<(String, String, String, String, f64)> = tx.query_row(
        EXISTING,
        named_params!{
            ":user_id": scope.user_id, ":channel": scope.channel, ":message_id": scope.message_id,
        },
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
    ).optional()?;
    if let Some((conversation, account, peer, native, stored_at)) = existing {
        if conversation != scope.conversation_id
            || account != scope.account_ref
            || peer != scope.peer_id
            || native != scope.provider_message_id
        {
            return Err(PollStoreError::ScopeConflict);
        }
        if !stored_at.is_finite() || stored_at <= 0.0 {
            return Err(PollStoreError::InvalidStoredObservation);
        }
        if observed_at <= stored_at {
            return Ok(ApplyStatus::Superseded);
        }
    }

    let aggregate_json = serde_json::to_string(&observation.aggregate())
        .map_err(|_| PollStoreError::InvalidStoredObservation)?;
    let changed = tx.execute(
        UPSERT,
        named_params! {
            ":user_id": scope.user_id, ":channel": scope.channel,
            ":message_id": scope.message_id, ":conversation_id": scope.conversation_id,
            ":account_ref": scope.account_ref, ":peer_id": scope.peer_id,
            ":provider_message_id": scope.provider_message_id,
            ":message_at": message_at, ":observed_at": observed_at,
            ":aggregate_json": aggregate_json,
        },
    )?;
    if changed != 1 {
        return Err(PollStoreError::ScopeConflict);
    }
    Ok(ApplyStatus::Stored)
}

#[cfg(test)]
#[path = "poll_observation_effect_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "poll_message_field.rs"]
mod message_field;

#[cfg(test)]
#[path = "poll_message_snapshot_fixture.rs"]
mod message_snapshot_fixture;
