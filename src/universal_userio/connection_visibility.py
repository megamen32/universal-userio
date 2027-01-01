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

    # Reuse account grants; reject paths without an auditable chat binding.
    if name not in TOOLS or principal.meeting_recorder:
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
    except (PermissionError, ValueError, TypeError, RuntimeError) as error:
        return {"ok": False, "error": str(error).strip("'")}
