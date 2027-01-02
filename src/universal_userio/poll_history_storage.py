"""SQLite adapter for aggregate observations in an admitted history page."""
import json

from .rust_core_binding import CoreBindingError, evaluate_result


def validate_aggregate(item, user_id, conversation, observed_at, evaluator):
    """Validate the wire aggregate, not a poll draft or a vote operation."""
    source = item["source"]
    scope = {
        "user_id": user_id, "channel": "telegram",
        "account_ref": conversation["account_ref"], "conversation_id": conversation["id"],
        "peer_id": conversation["peer_id"], "message_id": source["message_id"],
        "provider_message_id": source["provider_message_id"],
    }
    poll = item["poll"]
    if evaluator is not None:
        try:
            result = evaluate_result(evaluator, "history.project_poll_observation", {
                "scope": scope, "item": {"source": source, "at": item["at"], "poll": poll},
                "observed_at": observed_at,
            })
            if set(result) == {"poll"}:
                return result["poll"]
        except CoreBindingError:
            pass
    elif _aggregate_wire_shape(poll):
        return poll
    raise ValueError("invalid_provider_history")


def _aggregate_wire_shape(poll):
    # Explicit Python read-validation mode only. Reject extra fields rather
    # than persisting arbitrary provider JSON (such as voter identities).
    def count(value):
        return value is None or type(value) is int and 0 <= value < 2**64

    return (
        isinstance(poll, dict) and set(poll) == {"question", "options", "total_voters"}
        and isinstance(poll["question"], str) and count(poll["total_voters"])
        and isinstance(poll["options"], list)
        and all(isinstance(row, dict) and set(row) == {"text", "votes"}
                and isinstance(row["text"], str) and count(row["votes"]) for row in poll["options"])
    )


def write_polls(db, user_id, conversation, observed_at, observations):
    """Store only against the exact, live message already in the transaction."""
    db.executemany("""
        INSERT INTO poll_observations_v1 (
            user_id, channel, message_id, conversation_id, account_ref, peer_id,
            provider_message_id, message_at, observed_at, aggregate_json
        )
        SELECT m.user_id, m.source, m.message_id, c.id, c.account_ref, c.peer_id, ?, m.received_at, ?, ?
        FROM messages AS m JOIN conversations AS c ON c.user_id=m.user_id AND c.id=m.conversation_id
        WHERE m.user_id=? AND m.source='telegram' AND m.message_id=?
          AND m.deleted_at IS NULL AND m.received_at=?
          AND c.source='telegram' AND c.id=? AND c.account_ref=? AND c.peer_id=?
        ON CONFLICT (user_id, channel, message_id) DO UPDATE SET
            message_at=excluded.message_at, observed_at=excluded.observed_at,
            aggregate_json=excluded.aggregate_json
        WHERE excluded.observed_at > poll_observations_v1.observed_at
          AND excluded.conversation_id=poll_observations_v1.conversation_id
          AND excluded.account_ref=poll_observations_v1.account_ref
          AND excluded.peer_id=poll_observations_v1.peer_id
          AND excluded.provider_message_id=poll_observations_v1.provider_message_id
    """, [
        (provider_id, observed_at, json.dumps(poll, ensure_ascii=False, allow_nan=False),
         user_id, message_id, message_at, conversation["id"], conversation["account_ref"], conversation["peer_id"])
        for message_id, provider_id, message_at, poll in observations
    ])


def read_polls(db, user_id, conversation, message_ids):
    if conversation["source"] != "telegram" or not message_ids:
        return {}
    slots = ",".join("?" for _ in message_ids)
    rows = db.execute(f"""
        SELECT p.message_id, p.provider_message_id, p.message_at, p.observed_at, p.aggregate_json
        FROM poll_observations_v1 AS p
        JOIN messages AS m ON m.user_id=p.user_id AND m.source=p.channel AND m.message_id=p.message_id
           AND m.conversation_id=p.conversation_id AND m.received_at=p.message_at AND m.deleted_at IS NULL
        JOIN conversations AS c ON c.user_id=p.user_id AND c.id=p.conversation_id
           AND c.source=p.channel AND c.account_ref=p.account_ref AND c.peer_id=p.peer_id
        WHERE p.user_id=? AND p.channel='telegram' AND p.conversation_id=? AND p.account_ref=? AND p.peer_id=?
          AND p.message_id IN ({slots})
    """, (user_id, conversation["id"], conversation["account_ref"], conversation["peer_id"], *message_ids))
    return {row["message_id"]: row for row in rows}


def project_retained_poll(item, retained):
    """Expose the same selected snapshot for both provider and stored history."""
    clean = {key: value for key, value in item.items() if key not in {"poll", "poll_observed_at"}}
    coordinate = item["source"]
    row = retained.get(coordinate["message_id"])
    if row is not None and row["provider_message_id"] == coordinate["provider_message_id"] and row["message_at"] == item["at"]:
        clean.update(poll=json.loads(row["aggregate_json"]), poll_observed_at=row["observed_at"])
    return clean
