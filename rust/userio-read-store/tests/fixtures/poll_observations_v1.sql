-- Synthetic SQL reference matching the additive production schema.
-- Keep original messages/conversations untouched. The PK matches the
-- migrated legacy messages PK. Remaining source coordinates are immutable.
-- Bind named arguments only from PollObservation::record (after the caller
-- resolves canonical local/native IDs). observed_at uses legacy REAL seconds.
-- Provider IDs are not independently persisted in the legacy messages table.
-- The caller must enforce the existing canonical provider-ID resolution.
-- Equal observation times (including divergent observations) do not replace
-- the first record; absent polls do not invoke this statement.
-- schema
CREATE TABLE IF NOT EXISTS poll_observations_v1 (
    user_id TEXT NOT NULL,
    channel TEXT NOT NULL,
    message_id TEXT NOT NULL,
    conversation_id TEXT NOT NULL,
    account_ref TEXT NOT NULL,
    peer_id TEXT NOT NULL,
    provider_message_id TEXT NOT NULL,
    message_at REAL NOT NULL CHECK (message_at > 0),
    observed_at REAL NOT NULL CHECK (observed_at > 0),
    aggregate_json TEXT NOT NULL CHECK (json_valid(aggregate_json)),
    PRIMARY KEY (user_id, channel, message_id),
    FOREIGN KEY (user_id, channel, message_id)
      REFERENCES messages (user_id, source, message_id) ON DELETE CASCADE
);

-- upsert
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

-- read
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
