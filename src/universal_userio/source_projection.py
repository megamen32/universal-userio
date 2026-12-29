"""Canonical source/author projection shared by every reader of a message.

The stored ``messages.sender`` is the conversation counterpart, not necessarily
the author: an outgoing message the owner sent is stored with the interlocutor's
name. Any surface that reports who wrote a message must use these rules, so the
messenger API, search hits and the web UI cannot disagree about an author.
"""
from __future__ import annotations

import json
from typing import Any, Mapping

from .rust_core_binding import CoreBindingError, evaluate_result


_ROUTING_STRINGS = ("author_id", "author_name", "author_username", "author_first_name",
                    "author_last_name", "reply_to_message_id", "reply_to_msg_id",
                    "reply_to_top_id", "thread_id")
_ROUTING_FLAGS = ("forum_topic", "is_exact_account_mention", "is_reply_to_account")


def _routing_lexemes(routing):
    # Keep Python's exact permissive legacy coercions and identity booleans.
    return ({key: str(routing.get(key) or "") for key in _ROUTING_STRINGS}
            | {key: routing.get(key) is True for key in _ROUTING_FLAGS})


def _native_projection(evaluator, kind, value, routing):
    try:
        return evaluate_result(evaluator, "message.project_" + kind,
                               {kind:value,"routing":_routing_lexemes(routing)})
    except Exception:
        raise CoreBindingError() from None


def routing_for(attachments: Any) -> dict[str, Any]:
    """Provider routing metadata carried on the message, when present."""
    if isinstance(attachments, Mapping):
        candidates: list[Any] = [attachments]
    else:
        candidates = list(attachments or [])
    for attachment in candidates:
        try:
            item = attachment if isinstance(attachment, Mapping) else {}
        except TypeError:
            continue
        if item.get("kind") != "telegram_routing":
            continue
        try:
            parsed = json.loads(str(item.get("provider_ref") or "{}"))
        except (TypeError, ValueError):
            continue
        if isinstance(parsed, dict) and parsed:
            return parsed
    return {}


def canonical_author(*, channel: str, account_ref: str, conversation_kind: str, peer_id: str,
                     direction: str, sender: str, sender_name: str = "",
                     routing: Mapping[str, Any] | None = None,
                     gmail_sender_id: str = "", evaluator=None) -> dict[str, Any]:
    """Who actually wrote this message, and in which role.

    ``owner`` is the account that sent it, ``interlocutor`` the peer. The chat
    title never substitutes for the author of an outgoing message.
    """
    routing = dict(routing or {})
    if evaluator is not None:
        value = {"channel":channel, "account_ref":account_ref,
                 "conversation_kind":conversation_kind, "peer_id":peer_id,
                 "direction":direction, "sender":sender, "sender_name":sender_name,
                 "gmail_sender_id":gmail_sender_id}
        result = _native_projection(evaluator, "author", value, routing)
        if (type(result) is not dict or set(result) != {"id","name","username","first_name","last_name","role"}
                or not all(type(item) is str for item in result.values())
                or result["role"] not in {"owner","interlocutor"}):
            raise CoreBindingError()
        return result
    # REMOVE_AFTER 2027-03-31: retire only the duplicate Python author transformation;
    # after compiled message.project_author + authorized consumers and approval/source-hash
    # and media-coordinate parity, remove legacy branch, not routing lexemes or auth.
    outgoing = direction == "outgoing"
    if channel == "gmail":
        default_id = gmail_sender_id if outgoing else sender
    elif channel == "dion" and outgoing:
        default_id = account_ref.rsplit(":", 1)[-1] if account_ref.startswith("dion:") else sender
    elif channel == "telegram" and outgoing:
        default_id = account_ref.split(":", 1)[-1] if account_ref.startswith("telegram:") else sender
    elif channel == "telegram" and conversation_kind == "direct":
        default_id = peer_id
    else:
        default_id = sender
    name = (str(routing.get("author_name") or "") or sender_name
            or ("" if outgoing else sender))
    return {
        "id": str(routing.get("author_id") or default_id),
        "name": name,
        "username": str(routing.get("author_username") or ""),
        "first_name": str(routing.get("author_first_name") or ""),
        "last_name": str(routing.get("author_last_name") or ""),
        "role": "owner" if outgoing else "interlocutor",
    }


def canonical_source(*, account_ref: str, conversation_id: str, peer_id: str,
                     conversation_kind: str, channel: str, message_id: str,
                     provider_message_id: str, direction: str,
                     routing: Mapping[str, Any] | None = None,
                     thread_id: str = "", reply_to: str = "", evaluator=None) -> dict[str, Any]:
    """The exact source coordinates of one message, as the messenger API reports them."""
    routing = dict(routing or {})
    if evaluator is not None:
        identity = {"account_ref":account_ref,"conversation_id":conversation_id,
                    "peer_id":peer_id,"conversation_kind":conversation_kind,
                    "channel":channel,"message_id":message_id,
                    "provider_message_id":provider_message_id,"direction":direction}
        result = _native_projection(evaluator, "source",
                                    {**identity,"thread_id":thread_id,"reply_to":reply_to}, routing)
        # Those coordinates are fixed by the authorized caller, not derived by
        # projection. Preserve them exactly rather than trust a malformed ABI.
        if (type(result) is not dict
                or set(result) != set(identity) | {"thread_id","reply_to_provider_message_id","invocation"}
                or any(result[key] != value for key,value in identity.items())
                or type(result["thread_id"]) is not str
                or type(result["reply_to_provider_message_id"]) is not str):
            raise CoreBindingError()
        invocation = result["invocation"]
        if (type(invocation) is not dict or set(invocation) != {"mention","reply"}
                or not all(type(item) is bool for item in invocation.values())):
            raise CoreBindingError()
        return result
    # REMOVE_AFTER 2027-03-31: retire only the duplicate Python source-coordinate transformation;
    # message.project_source must prove exact source identity, reply/topic, invocation,
    # approval digest and provider media-coordinate parity before removing this branch.
    parent = reply_to or routing.get('reply_to_message_id') or routing.get('reply_to_msg_id') or ''
    topic = thread_id or routing.get('reply_to_top_id') or routing.get('thread_id')
    if not topic and channel == 'telegram' and routing.get('forum_topic') is True:
        topic = parent
    return {
        "account_ref": account_ref, "conversation_id": conversation_id, "peer_id": peer_id,
        "conversation_kind": conversation_kind, "message_id": message_id,
        "provider_message_id": provider_message_id, "channel": channel,
        "direction": direction,
        "thread_id": str(topic or ''),
        "reply_to_provider_message_id": str(parent),
        "invocation": {"mention": routing.get("is_exact_account_mention") is True,
                       "reply": routing.get("is_reply_to_account") is True},
    }
