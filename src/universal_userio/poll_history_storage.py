"""Transitional SQLite effect for the already admitted legacy selected history page.

REMOVE_AFTER 2027-03-31: replace this bridge with the native canonical scoped
history receipt producer and retained PollObservation effect once both are
active. This module owns no provider authorization or account selection.
"""
import json
import math

from . import rust_core_binding as core

# These queries mirror the exact scope/timestamp/ordering contract of the
# native PollObservation effect, but run inside the legacy passive transaction.
CURRENT = """
SELECT m.received_at
FROM messages AS m JOIN conversations AS c
 ON c.user_id=m.user_id AND c.id=m.conversation_id
WHERE m.user_id=:user_id AND m.source=:channel AND m.message_id=:message_id
 AND m.conversation_id=:conversation_id AND m.deleted_at IS NULL
 AND c.source=:channel AND c.account_ref=:account_ref AND c.peer_id=:peer_id
"""
EXISTING = """
SELECT conversation_id, account_ref, peer_id, provider_message_id, observed_at
FROM poll_observations_v1
WHERE user_id=:user_id AND channel=:channel AND message_id=:message_id
"""
UPSERT = """
INSERT INTO poll_observations_v1(user_id,channel,message_id,conversation_id,
 account_ref,peer_id,provider_message_id,message_at,observed_at,aggregate_json)
VALUES(:user_id,:channel,:message_id,:conversation_id,:account_ref,:peer_id,
 :provider_message_id,:message_at,:observed_at,:aggregate_json)
ON CONFLICT(user_id,channel,message_id) DO UPDATE SET
 message_at=excluded.message_at, observed_at=excluded.observed_at, aggregate_json=excluded.aggregate_json
WHERE excluded.observed_at>poll_observations_v1.observed_at
 AND excluded.conversation_id=poll_observations_v1.conversation_id
 AND excluded.account_ref=poll_observations_v1.account_ref
 AND excluded.peer_id=poll_observations_v1.peer_id
 AND excluded.provider_message_id=poll_observations_v1.provider_message_id
"""
READ = """
SELECT p.message_at,p.observed_at,p.aggregate_json
FROM poll_observations_v1 AS p JOIN messages AS m
 ON m.user_id=p.user_id AND m.source=p.channel AND m.message_id=p.message_id
 AND m.conversation_id=p.conversation_id
JOIN conversations AS c ON c.user_id=p.user_id AND c.id=p.conversation_id
WHERE p.user_id=:user_id AND p.channel=:channel AND p.message_id=:message_id
 AND p.conversation_id=:conversation_id AND p.account_ref=:account_ref
 AND p.peer_id=:peer_id AND p.provider_message_id=:provider_message_id
 AND m.deleted_at IS NULL AND m.received_at=p.message_at
 AND c.source=p.channel AND c.account_ref=p.account_ref AND c.peer_id=p.peer_id
"""


def _scope(user_id, account_ref, conv, message_id, provider_id):
    """Only existing canonical Telegram coordinates; not a new grant."""
    peer = conv["peer_id"]
    if (conv["source"] != "telegram" or conv["account_ref"] != account_ref
            or not isinstance(provider_id, str) or not provider_id
            or not provider_id.isascii() or not provider_id.isdecimal()
            or provider_id[0] == "0"
            or message_id not in (f"{account_ref}|{peer}:{provider_id}", f"{peer}:{provider_id}")):
        return None
    return {"user_id":user_id,"channel":"telegram","account_ref":account_ref,
            "conversation_id":conv["id"],"peer_id":peer,"message_id":message_id,
            "provider_message_id":provider_id}


def _exact_time(value):
    return ((type(value) is int and 0 < value <= 2**53)
            or (type(value) is float and math.isfinite(value) and value > 0))


def _read_poll(db, scope, message_at, evaluator):
    if not _exact_time(message_at):
        return None, False
    row = db.execute(READ, scope).fetchone()
    if row is None or row["message_at"] != message_at:
        return None, False
    try:
        aggregate = json.loads(row["aggregate_json"])
        item = {"source":{k:v for k,v in scope.items() if k != "user_id"},
                "at":row["message_at"],"poll":aggregate}
        result = core.evaluate_result(evaluator, "history.project_poll_observation",
                                     {"scope":scope,"item":item,"observed_at":row["observed_at"]})
        if (type(result) is not dict or set(result) != {"poll"}
                or json.dumps(result["poll"],sort_keys=True,allow_nan=False)
                != json.dumps(aggregate,sort_keys=True,allow_nan=False)):
            raise core.CoreBindingError()
        return result["poll"], True
    except (core.CoreBindingError, TypeError, ValueError):
        raise ValueError("invalid_provider_history") from None


def persist_selected_polls(store, user_id, account_ref, conv, messages, observations, evaluator):
    """Run only inside ingest_history_page's already-owned transaction."""
    db = store._connection
    if not db.in_transaction or evaluator is None:
        raise ValueError("provider_history_scope_conflict")
    by_id = {m.message_id:m for m in messages if m.source == "telegram"}
    retained = {}
    for observation in observations:
        message_id, provider_id, message_at, observed_at, poll = observation
        scope = _scope(user_id, account_ref, conv, message_id, provider_id)
        message = by_id.get(message_id)
        if (scope is None or message is None or message.peer_id != scope["peer_id"]
                or not _exact_time(message_at) or not _exact_time(observed_at)
                or message.received_at != message_at
                or message_id in retained):
            raise ValueError("provider_history_scope_conflict")
        current = db.execute(CURRENT, scope).fetchone()
        if current is None or current["received_at"] != message_at:
            raise ValueError("provider_history_scope_conflict")
        previous = db.execute(EXISTING, scope).fetchone()
        if previous is not None and tuple(previous)[:4] != (
                scope["conversation_id"],account_ref,scope["peer_id"],provider_id):
            raise ValueError("provider_history_scope_conflict")
        db.execute(UPSERT, {**scope,"message_at":message_at,"observed_at":observed_at,
                            "aggregate_json":json.dumps(poll,ensure_ascii=False,allow_nan=False)})
        current_poll, found = _read_poll(db, scope, message_at, evaluator)
        if not found:
            raise ValueError("provider_history_scope_conflict")
        retained[message_id] = current_poll
    return retained


def attach_retained_polls(store, user_id, account_ref, conv, messages):
    """Replace only Telegram cache poll fields with the selected local observation."""
    evaluator = core.store_read_evaluator(store)
    if conv["source"] != "telegram" or evaluator is None:
        return messages
    projected = []
    with store._lock:
        for item in messages:
            clean = {k:v for k,v in item.items() if k != "poll"}
            source = item.get("source")
            if isinstance(source, dict):
                scope = _scope(user_id, account_ref, conv, source.get("message_id"),
                               source.get("provider_message_id"))
                if scope is not None and all(source.get(key) == value
                       for key,value in scope.items() if key != "user_id"):
                    poll, found = _read_poll(store._connection, scope, item.get("at"), evaluator)
                    if found:
                        clean["poll"] = poll
            projected.append(clean)
    return projected
