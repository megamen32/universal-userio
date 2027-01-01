"""Existing voice-call dispatch with a fail-closed chat binding for hidden connections."""

import re

from .connection_visibility import CLOSED, SCOPE_DENIED, require_visible

CALL_TOOLS = frozenset(f"userio.calls.{provider}.{operation}"
                       for provider in ("matrix", "telegram") for operation in ("start", "get", "stop"))


def allowed_call(principal, name):
    # The ordinary full credential can call. Do not extend existing scoped
    # messenger credentials (which have a different call contract).
    return (name in CALL_TOOLS and not principal.read_only and not principal.meeting_recorder
            and principal.messenger_accounts is None and principal.messenger_grants is None)


def _require_target(store, principal, provider, record):
    ref = record.get("account_ref")
    account = next((a for a in store.accounts(user_id=principal.user_id)
                    if a["id"] == ref and a["provider"] == provider and a["enabled"]
                    and "read" in a["capabilities"]), None)
    if account is None:
        raise PermissionError(CLOSED)
    target = record.get("target")
    peer = target if provider == "telegram" else record.get("room_id")
    if not isinstance(peer, str) or not isinstance(target, str):
        raise PermissionError(CLOSED)
    if provider == "telegram" and not re.fullmatch(r"[1-9][0-9]{0,18}", peer):
        raise PermissionError(CLOSED)
    if provider == "matrix" and (not peer.startswith("!") or not target.startswith("@")):
        raise PermissionError(CLOSED)
    with store._lock:
        rows = store._connection.execute(
            "SELECT id,conversation_kind FROM conversations WHERE user_id=? AND account_ref=? AND peer_id=?",
            (principal.user_id, ref, peer),
        ).fetchall()
    ids = {store.resolve_conversation_id(row["id"], user_id=principal.user_id) for row in rows}
    if len(ids) != 1 or provider == "telegram" and any(row["conversation_kind"] != "direct" for row in rows):
        raise PermissionError(CLOSED)
    require_visible(principal, ids.pop())
    if provider == "matrix":
        # The existing Matrix manager checks actual joined_members and the
        # credential-bound self identity if participants is supplied. The
        # account display identity is only an assertion to that manager.
        own_id = account["display_name"]
        if not isinstance(own_id, str) or not own_id.startswith("@") or own_id == target:
            raise PermissionError(CLOSED)
        return [own_id, target]
    return None


def dispatch_voice_call(store, service, principal, name, args):
    if name not in CALL_TOOLS:
        raise KeyError("unknown call operation")
    provider, operation = name.split(".")[-2:]
    if provider == "matrix":
        from .matrix_calls import calls_for
    else:
        from .telegram_calls import calls_for
    calls = calls_for(service)
    user_id = principal.user_id
    bound = bool(principal.hidden_chats)
    if bound and not allowed_call(principal, name):
        raise PermissionError(SCOPE_DENIED)
    required = "read" if operation == "get" else "send"
    if not store.capability_enabled(required, user_id=user_id):
        raise PermissionError(f"{required}_capability_disabled")
    if operation == "start":
        if provider == "telegram" and principal.messenger_accounts is not None                 and args.get("account_ref") not in principal.messenger_accounts:
            raise PermissionError("account_scope_denied")
        if bound:
            participants = _require_target(store, principal, provider, args)
            if provider == "matrix":
                args = {**args, "participants": participants}
        call = calls.start(user_id=user_id, **args)
    else:
        call_id = args.get("call_id")
        if not isinstance(call_id, str) or not call_id.strip():
            raise ValueError("call_id is required")
        call_id = call_id.strip()
        if bound or provider == "telegram" and principal.messenger_accounts is not None:
            try:
                record = calls.get(call_id, user_id)
            except (KeyError, ValueError):
                if bound:
                    raise PermissionError(CLOSED) from None
                raise
            if bound:
                _require_target(store, principal, provider, record)
            if provider == "telegram" and principal.messenger_accounts is not None                     and record["account_ref"] not in principal.messenger_accounts:
                raise PermissionError("account_scope_denied")
            call = record if operation == "get" else calls.stop(call_id, user_id)
        else:
            call = calls.get(call_id, user_id) if operation == "get" else calls.stop(call_id, user_id)
    return {"ok": True, "call": call}
