# Connection-scoped read policy shared by all authenticated tool transports.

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


def dispatch(store, service, principal, name, args):
    from .scoped_permissions import dispatch_scoped, enforce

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
        accounts = [a for a in store.accounts(user_id=principal.user_id)
                    if a["enabled"] and "read" in a["capabilities"]
                    and (principal.messenger_accounts is None or a["id"] in principal.messenger_accounts)]
        owned = {a["id"] for a in accounts}
        grants = principal.messenger_grants
        if grants is None:
            grants = tuple({"account_ref": ref, "access": "read_only", "chats": None} for ref in sorted(owned))
        else:
            grants = tuple(g for g in grants if g["account_ref"] in owned)
        scoped = replace(principal, messenger_grants=grants)
        if name == "userio.accounts.list":
            visible_accounts = {g["account_ref"] for g in grants}
            return {"ok": True, "accounts": [
                {key: value for key, value in a.items() if key != "credential_ref"}
                for a in accounts if a["id"] in visible_accounts
            ]}
        if name == "userio.conversation.get":
            from .scoped_permissions import _scoped_conversation
            conversation, _ = _scoped_conversation(store, principal, None, chat_id=args.get("conversation_id"))
            from .mcp_dispatch import UserIOToolDispatcher
            dispatcher = UserIOToolDispatcher(store, service)
            dispatcher._attach_task_reply_associations(
                conversation.get("messages"),
                conversation_id=str(conversation["id"]),
                user_id=principal.user_id,
            )
            return {"ok": True, "conversation": conversation}
        if name in {"userio.inbox.list_new", "userio.workspace.poll"}:
            # Account-scoped connections use their account events instead.
            if principal.messenger_accounts is not None or principal.messenger_grants is not None:
                raise PermissionError(SCOPE_DENIED)
            if name == "userio.workspace.poll":
                page = store.workspace_events(after=args.get("after", 0), limit=args.get("limit", 50),
                                              user_id=principal.user_id, hidden_chats=principal.hidden_chats)
                from .mcp_dispatch import UserIOToolDispatcher
                page["events"] = [UserIOToolDispatcher._workspace_event(e) for e in page["events"]]
                return {"ok": True, "schema": "universal.workspace-events.v1", **page}
            limit = args.get("limit", 50)
            if type(limit) is not int or not 1 <= limit <= 100:
                raise ValueError("limit_must_be_1_to_100")
            messages = store.new_messages(
                source=args.get("channel"), limit=limit, user_id=principal.user_id,
                hidden_chats=tuple(scoped_ignored_chats(store, principal, args)))
            from .mcp_dispatch import UserIOToolDispatcher
            dispatcher = UserIOToolDispatcher(store, service)
            for message in messages:
                conversation_id = str(message.get("conversation_id") or "")
                if conversation_id:
                    dispatcher._attach_task_reply_association(
                        message, conversation_id=conversation_id, user_id=principal.user_id,
                    )
            return {"ok": True, "messages": messages}
        if name == "userio.channels.read":
            enforce(store, scoped, name, args)
            ignored = scoped_ignored_chats(store, scoped, args)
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
        return dispatch_scoped(store, service, scoped, name, args)
    except KeyError as error:
        # Keep the requested denial text without distinguishing hidden from absent chats.
        return {"ok": False, "error": CLOSED if error.args == ("chat_not_found",) else str(error).strip("'")}
    except (PermissionError, ValueError, TypeError) as error:
        return {"ok": False, "error": str(error).strip("'")}
