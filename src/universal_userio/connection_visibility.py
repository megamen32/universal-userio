# Connection-scoped read policy shared by all authenticated tool transports.

import json
from dataclasses import replace

CLOSED = "closed for this connection"
SCOPE_DENIED = "connection_read_scope_only"
TOOLS = frozenset({
    "search", "fetch",
    "userio.accounts.list", "userio.channels.list", "userio.channels.search",
    "userio.channels.read", "userio.channels.export", "userio.inbox.list_new",
    "userio.conversation.get", "userio.messenger.history",
    "userio.messenger.events", "userio.workspace.poll",
})

# Writes with a durable, existing-chat binding. Account-wide sends, contact
# resolution, forwarding, sharing and other unbound operations remain denied.
WRITE_TOOLS = frozenset({
    "userio.messages.prepare", "userio.messages.send", "userio.messages.schedule",
    "userio.draft.status", "userio.draft.reconcile_delivery",
    "userio.messages.scheduled_list", "userio.messages.scheduled_edit",
    "userio.messages.scheduled_cancel",
    "userio.messenger.propose", "userio.messenger.approve", "userio.messenger.get",
})


def canonical_chat_ids(store, user_id, ids):
    return frozenset(store.resolve_conversation_id(cid.strip(), user_id=user_id) for cid in ids)


def scoped_ignored_chats(store, principal, args):
    ids = args.get("ignored_chats", [])
    if not isinstance(ids, list) or len(ids) > 100 or any(not isinstance(cid, str) for cid in ids):
        raise ValueError("invalid_ignored_chats")
    return canonical_chat_ids(store, principal.user_id, ids).union(principal.hidden_chats)


def require_visible(principal, conversation_id):
    if conversation_id in principal.hidden_chats:
        raise PermissionError(CLOSED)


def read_accounts(store, principal):
    return [a for a in store.accounts(user_id=principal.user_id)
            if a["enabled"] and "read" in a["capabilities"]
            and (principal.messenger_accounts is None or a["id"] in principal.messenger_accounts)]


def read_grants(principal, accounts, *, stored_chats=False):
    owned = {a["id"] for a in accounts}
    if principal.messenger_grants is not None:
        return tuple(g for g in principal.messenger_grants if g["account_ref"] in owned)
    if stored_chats and principal.messenger_accounts is None:
        # Legacy local conversations need not belong to a registered account.
        # This is not a provider grant and never extends an explicit scope.
        owned.add("")
    return tuple({"account_ref": ref, "access": "read_only", "chats": None} for ref in sorted(owned))


def can_write(principal):
    return not principal.read_only and not principal.meeting_recorder and (
        principal.messenger_grants is not None
        and any(g["access"] == "read_write" for g in principal.messenger_grants)
        or principal.messenger_accounts is None and principal.messenger_grants is None
    )


def allowed_tool(principal, name):
    from .connection_calls import allowed_call
    return name in TOOLS or can_write(principal) and name in WRITE_TOOLS or allowed_call(principal, name)


def write_grants(principal, accounts):
    # A full token keeps its existing reply rights only for owned, readable,
    # reply-capable accounts; scoped tokens never gain new grants.
    writable = {a["id"] for a in accounts if "reply" in a["capabilities"]}
    return tuple(g for g in read_grants(principal, accounts) if g["account_ref"] in writable) if (
        principal.messenger_grants is not None
    ) else tuple({"account_ref": ref, "access": "read_write", "chats": None}
                 for ref in sorted(writable))


def _chat_write(store, service, principal, name, args):
    from .scoped_permissions import dispatch_scoped

    if not can_write(principal):
        raise PermissionError(SCOPE_DENIED)
    if name == "userio.messages.prepare" and (not args.get("conversation_id") or "identifier" in args):
        raise PermissionError(SCOPE_DENIED)
    if name == "userio.messenger.propose" and args.get("action") not in {"reply", "edit", "file", "sticker"}:
        raise PermissionError(SCOPE_DENIED)
    if name == "userio.messenger.propose":
        # The provider must not be queried for a missing, hidden or
        # differently-owned chat; return the same response for all.
        cid = args.get("conversation_id")
        if not isinstance(cid, str) or not cid:
            raise PermissionError(CLOSED)
        cid = store.resolve_conversation_id(cid, user_id=principal.user_id)
        require_visible(principal, cid)
        with store._lock:
            row = store._connection.execute(
                "SELECT account_ref FROM conversations WHERE user_id=? AND id=?",
                (principal.user_id, cid),
            ).fetchone()
        if row is None or row["account_ref"] != args.get("account_ref"):
            raise PermissionError(CLOSED)
    if name in {"userio.messenger.approve", "userio.messenger.get"}:
        with store._lock:
            row = (store._connection.execute(
                "SELECT envelope FROM messenger_actions WHERE user_id=? AND id=?",
                (principal.user_id, args.get("action_id")),
            ).fetchone() if store._table_exists("messenger_actions") else None)
        if row is None:
            raise PermissionError(CLOSED)
        envelope = json.loads(row["envelope"])
        cid = envelope.get("conversation_id")
        if not isinstance(cid, str) or not cid or envelope.get("action") not in {"reply", "edit", "file", "sticker"}:
            raise PermissionError(CLOSED)
        require_visible(principal, store.resolve_conversation_id(cid, user_id=principal.user_id))
    scoped = replace(principal, messenger_grants=write_grants(principal, read_accounts(store, principal)))
    if name in {"userio.draft.status", "userio.draft.reconcile_delivery"}:
        return _draft_recovery(store, service, scoped, name, args)
    try:
        # The existing scoped authorization checks the exact target before
        # creating a draft or approving an independently supplied draft id.
        return dispatch_scoped(store, service, scoped, name, args)
    except KeyError:
        # An absent draft/chat must not be distinguishable from a hidden one.
        raise PermissionError(CLOSED) from None


def _draft_recovery(store, service, principal, name, args):
    from .draft_status import read_draft_status
    from .mcp_surface import UserIOMcpSurface
    from .scoped_permissions import _scoped_conversation

    if not store.capability_enabled("send", user_id=principal.user_id):
        raise PermissionError("send_capability_disabled")
    if name == "userio.draft.status":
        # Counter-read needs the exact chat and the original draft/request ID.
        # The dispatch guard checks hidden chat IDs; the existing counter-read
        # checks the write grant and the draft's real conversation binding.
        result = read_draft_status(store, principal, args)
        if result.get("error") in {"conversation_not_found", "draft_scope_denied"}:
            raise PermissionError(CLOSED)
        if result.get("error") == "draft_not_found":
            # A draft outside the requested visible chat must not reveal that
            # its ID exists elsewhere. Preserve the exact-chat absent result.
            return {"ok": True, "draft": {"state": "absent"}}
        return result

    # Reconciliation must bind the original durable draft, not a chat
    # supplied in the expected snapshot. Never consult a provider before
    # verifying ownership, visibility and the existing write grant.
    draft_id = args.get("draft_id")
    if not isinstance(draft_id, str) or not draft_id:
        raise ValueError("draft_id is required")
    try:
        draft = store.draft(draft_id, user_id=principal.user_id)
        _, access = _scoped_conversation(store, principal, None, chat_id=draft.conversation_id)
        if access != "read_write":
            raise PermissionError(CLOSED)
    except (KeyError, PermissionError):
        raise PermissionError(CLOSED) from None
    return UserIOMcpSurface(store, service, principal)._reconcile_delivery(args, principal)


def chat_grants_sql(grants, *, alias="c"):
    """Match the account and its chat allow-list on a canonical ``c`` row."""
    scope = {g["account_ref"]: None if g["chats"] is None else
             [chat["conversation_id"] for chat in g["chats"]] for g in grants}
    return (
        f"EXISTS (SELECT 1 FROM json_each(?) AS g WHERE g.key={alias}.account_ref "
        f"AND (g.type='null' OR {alias}.id IN (SELECT value FROM json_each(g.value))))",
        json.dumps(scope),
    )


def stored_read_principal(store, principal):
    if (principal.meeting_recorder or
            principal.messenger_accounts is not None and principal.messenger_grants is None):
        raise PermissionError(SCOPE_DENIED)
    if not store.capability_enabled("read", user_id=principal.user_id):
        raise PermissionError("read_capability_disabled")
    return replace(principal, messenger_grants=read_grants(
        principal, read_accounts(store, principal), stored_chats=True))


def _channels(store, principal, name, args):
    from .adapters import _public_channel, stored_chat_fields
    from .rust_core_binding import store_read_evaluator
    from .search_surface import search_tool_response, with_chat_results

    ignored = scoped_ignored_chats(store, principal, args)
    listing = name == "userio.channels.list"
    limit = args.get("limit", 100)
    if type(limit) is not int or not 1 <= limit <= 100:
        raise ValueError("limit_must_be_1_to_100")
    if not listing or str(args.get("search") or "").strip():
        found = search_tool_response(
            store, {**args, "limit": limit}, user_id=principal.user_id,
            source=args.get("channel"), excluded_chats=ignored,
            chat_grants=principal.messenger_grants,
        )
        return with_chat_results(found) if listing else found
    rows = store.conversations(
        source=args.get("channel"), account_ref=args.get("account_ref"),
        conversation_ids=args.get("conversation_ids"), limit=limit,
        user_id=principal.user_id, hidden_chats=tuple(ignored),
        chat_grants=principal.messenger_grants,
    )
    evaluator = store_read_evaluator(store)
    return {"ok": True, "chats": [
        {"id": row["id"], "channel": _public_channel(str(row["source"])),
         **stored_chat_fields(row, evaluator=evaluator)}
        for row in rows
    ]}


def dispatch(store, service, principal, name, args):
    from .mcp_dispatch import UserIOToolDispatcher
    from .scoped_permissions import _scoped_conversation, dispatch_scoped, enforce
    from .service import DeliveryUnavailableError

    # Reuse account grants; reject paths without an auditable chat binding.
    if not allowed_tool(principal, name) or principal.meeting_recorder:
        return {"ok": False, "error": SCOPE_DENIED}
    if (principal.messenger_accounts is not None and principal.messenger_grants is None
            and not name.startswith("userio.messenger.")):
        return {"ok": False, "error": SCOPE_DENIED}
    if not store.capability_enabled("read", user_id=principal.user_id):
        return {"ok": False, "error": "read_capability_disabled"}
    try:
        # Refuse before opening a chat or calling a connector.
        for key in ("chat_id", "conversation_id"):
            value = args.get(key)
            if value and name != "userio.channels.search":
                cid = store.resolve_conversation_id(str(value).strip(), user_id=principal.user_id)
                require_visible(principal, cid)
        if name in WRITE_TOOLS:
            return _chat_write(store, service, principal, name, args)
        from .connection_calls import CALL_TOOLS, dispatch_voice_call
        if name in CALL_TOOLS:
            return dispatch_voice_call(store, service, principal, name, args)
        accounts = read_accounts(store, principal)
        grants = read_grants(principal, accounts, stored_chats=not name.startswith("userio.messenger."))
        scoped = replace(principal, messenger_grants=grants)
        if name == "userio.accounts.list":
            visible_accounts = {g["account_ref"] for g in grants}
            return {"ok": True, "accounts": [
                {key: value for key, value in a.items() if key != "credential_ref"}
                for a in accounts if a["id"] in visible_accounts
            ]}
        if name in {"userio.channels.list", "userio.channels.search"}:
            enforce(store, scoped, name, args)
            return _channels(store, scoped, name, args)
        if name == "userio.conversation.get":
            ignored = scoped_ignored_chats(store, scoped, args)
            conversation, _ = _scoped_conversation(store, scoped, None, chat_id=args.get("conversation_id"))
            if conversation["id"] in ignored:
                raise KeyError("chat_not_found")
            UserIOToolDispatcher(store, service)._attach_task_reply_associations(
                conversation.get("messages"), conversation_id=conversation["id"], user_id=principal.user_id,
            )
            return {"ok": True, "conversation": conversation}
        if name in {"userio.inbox.list_new", "userio.workspace.poll"}:
            # Account-scoped connections use their account events instead.
            if principal.messenger_accounts is not None or principal.messenger_grants is not None:
                raise PermissionError(SCOPE_DENIED)
            if name == "userio.workspace.poll":
                page = store.workspace_events(after=args.get("after", 0), limit=args.get("limit", 50),
                                              user_id=principal.user_id, hidden_chats=principal.hidden_chats)
                page["events"] = [UserIOToolDispatcher._workspace_event(e) for e in page["events"]]
                return {"ok": True, "schema": "universal.workspace-events.v1", **page}
            limit = args.get("limit", 50)
            if type(limit) is not int or not 1 <= limit <= 100:
                raise ValueError("limit_must_be_1_to_100")
            messages = store.new_messages(
                source=args.get("channel"), limit=limit, user_id=principal.user_id,
                hidden_chats=tuple(scoped_ignored_chats(store, principal, args)))
            dispatcher = UserIOToolDispatcher(store, service)
            for message in messages:
                cid = str(message.get("conversation_id") or "")
                if cid:
                    dispatcher._attach_task_reply_association(
                        message, conversation_id=cid, user_id=principal.user_id,
                    )
            return {"ok": True, "messages": messages}
        if name == "userio.channels.read":
            conversation, _ = _scoped_conversation(
                store, scoped, args.get("channel"), chat_id=args.get("chat_id"), message_id=args.get("message_id"),
            )
            ignored = scoped_ignored_chats(store, scoped, args)
            if conversation["id"] in ignored:
                raise KeyError("chat_not_found")
            from .connector_contract import configured_read
            result = configured_read(store, service, scoped, args)
            if result is not None:
                record = result.get("chat") or result.get("message") or {}
                cid = record.get("conversation_id") or record.get("id")
                require_visible(scoped, cid)
                if cid in ignored:
                    raise KeyError("chat_not_found")
                from .mcp_surface import UserIOMcpSurface
                return UserIOMcpSurface(store, service, scoped)._include_read_media(
                    {"ok": True, **result}, arguments=args, principal=scoped)
        result = dispatch_scoped(store, service, scoped, name, args)
        if name == "userio.messenger.history" and not result.get("ok") and result.get("error") == "conversation_not_found":
            return {"ok": False, "error": CLOSED}
        return result
    except KeyError as error:
        # Keep the requested denial text without distinguishing hidden from absent chats.
        return {"ok": False, "error": CLOSED if error.args == ("chat_not_found",) else str(error).strip("'")}
    except DeliveryUnavailableError as error:
        from .error_formatting import format_tool_error
        message = ("delivery outcome is unknown; reconciliation is required before retry"
                   if error.code == "delivery_outcome_unknown" else format_tool_error(error))
        return {"ok": False, "error": message, "code": error.code, "retry_allowed": False}
    except (PermissionError, ValueError, TypeError, RuntimeError) as error:
        return {"ok": False, "error": str(error).strip("'")}
