"""Selected local pure SDK projection for already-read Telegram/WhatsApp data.

The caller retains transport, queue draining, identity mapping and authority.
No provider, credentials, send, cursor, or stored-history route lives here.
An absent evaluator is the adapter's explicit legacy rollback; a selected
evaluator failure remains an error.
"""
from collections.abc import Mapping

from userio_adapter_sdk import ChatMessage, ChatSummary
from .rust_core_binding import CoreBindingError, evaluate_result


_MESSAGE_FIELDS = {
    "chat_id", "id", "text", "sender_id", "date", "media_type", "filename",
    "caption", "buttons", "out", "reply_to_msg_id", "provider_message_id",
    "provider_reply_to_message_id",
}


def _id(value, *, optional=False):
    if optional and value is None:
        return None
    if type(value) not in (str, int):
        raise CoreBindingError()
    return value


def _optional_text(value):
    if value is not None and type(value) is not str:
        raise CoreBindingError()
    return value


def _same(actual, expected):
    return type(actual) is type(expected) and actual == expected


def _message_dto(result, expected, *, date=None):
    if (type(result) is not dict or set(result) != _MESSAGE_FIELDS
            or any(not _same(result[key], value) for key, value in expected.items())
            or type(result["text"]) is not str
            or (result["media_type"] is not None and type(result["media_type"]) is not str)
            or result["date"] is not None or result["provider_message_id"] is not None
            or result["provider_reply_to_message_id"] is not None):
        raise CoreBindingError()
    # The legacy Telegram datetime object is not serialized or reconstructed
    # by the native display layer. Preserve exactly the observed object.
    return ChatMessage(**{**result, "date": date})


def _wa_scalar(value):
    if not value:
        return None
    if type(value) not in (str, bool, int):
        # Defer an unsupported scalar to whichever text fallback actually
        # consumes it. An irrelevant caption cannot break a valid earlier
        # message. Do not copy the arbitrary provider object itself.
        return {"invalid_provider_scalar": True}
    return value


def _wa_field(value, key):
    return _wa_scalar(value.get(key)) if isinstance(value, Mapping) else None


def whatsapp_project_message(evaluate, *, item, bridge_id, stable_ref_id, chat_id, out):
    message = item.get("message") or {}
    # Only the legacy read presentation fields cross the local pure boundary.
    # Never serialize the entire provider object or any unused metadata.
    prepared = {}
    if isinstance(message, Mapping):
        prepared["conversation"] = _wa_field(message, "conversation")
        prepared["extendedTextMessage"] = {"text": _wa_field(message.get("extendedTextMessage"), "text")}
        for kind in ("imageMessage", "videoMessage", "documentMessage"):
            prepared[kind] = {"caption": _wa_field(message.get(kind), "caption")}
    result = evaluate_result(evaluate, "whatsapp.project_message", {
        "item": {"key": {"id": bridge_id, "remoteJid": chat_id, "fromMe": out},
                 "message": prepared},
        "bridge_id": bridge_id, "stable_ref_id": stable_ref_id,
    })
    return _message_dto(result, {
        "chat_id":chat_id, "id":stable_ref_id, "sender_id":chat_id, "out":out,
        "filename":None, "caption":None, "buttons":[], "reply_to_msg_id":None,
        "media_type":None,
    })


def _whatsapp_summary_dto(result, chat_id):
    if (type(result) is not dict or set(result) != {"id","title","username","kind","unread_count"}
            or not _same(result["id"],chat_id) or not _same(result["title"],chat_id)
            or result["username"] is not None or result["kind"] != "dm"
            or type(result["unread_count"]) is not int or result["unread_count"] != 0):
        raise CoreBindingError()
    return ChatSummary(**result)


def whatsapp_project_summary(evaluate, chat_id):
    result = evaluate_result(evaluate, "whatsapp.project_summary", {"chat_id":chat_id})
    return _whatsapp_summary_dto(result, chat_id)


def whatsapp_project_summaries(evaluate, chat_ids):
    # Only IDs from already observed SDK messages cross the local boundary.
    # Preserve the old empty-inbox behavior without invoking the evaluator.
    ids = list(chat_ids)
    if any(type(chat_id) is not str for chat_id in ids):
        raise CoreBindingError()
    if not any(ids):
        return []
    result = evaluate_result(evaluate, "whatsapp.project_summaries", {"chat_ids":ids})
    # Verify exact membership and first-observed order before exposing DTOs.
    expected = list(dict.fromkeys(chat_id for chat_id in ids if chat_id))
    if type(result) is not list or len(result) != len(expected):
        raise CoreBindingError()
    return [_whatsapp_summary_dto(row, chat_id) for row, chat_id in zip(result, expected)]


def telegram_project_dialog(evaluate, dialog):
    entity = getattr(dialog, "entity", dialog)
    chat_id = _id(getattr(dialog, "id", getattr(entity, "id", None)))
    username = _optional_text(getattr(entity, "username", None))
    result = evaluate_result(evaluate, "telegram.project_dialog", {
        "id":chat_id, "dialog_title":_optional_text(getattr(dialog, "title", None)),
        "entity_title":_optional_text(getattr(entity, "title", None)),
        "first_name":_optional_text(getattr(entity, "first_name", None)),
        "username":username, "broadcast":bool(getattr(entity, "broadcast", False)),
        "megagroup":bool(getattr(entity, "megagroup", False)),
        "group":bool(getattr(entity, "group", False)),
        "unread_count":int(getattr(dialog, "unread_count", 0) or 0),
    })
    if (type(result) is not dict or set(result) != {"id","title","username","kind","unread_count"}
            or not _same(result["id"],chat_id) or not _same(result["username"],username)
            or type(result["title"]) is not str or result["kind"] not in ("channel","group","user")
            or type(result["unread_count"]) is not int or result["unread_count"] < 0):
        raise CoreBindingError()
    return ChatSummary(**result)


def telegram_project_message(evaluate, *, chat_id, raw):
    chat_id = _id(chat_id)
    message_id = int(getattr(raw, "id", 0))
    sender_id = _id(getattr(raw, "sender_id", None), optional=True)
    reply = getattr(raw, "reply_to_msg_id", None)
    if reply is not None and type(reply) is not int:
        raise CoreBindingError()
    document = getattr(raw, "document", None)
    file_info = getattr(raw, "file", None)
    filename = _optional_text(getattr(file_info, "name", None))
    caption = _optional_text(getattr(raw, "caption", None))
    buttons = [[str(getattr(button,"text","") or "") for button in row]
               for row in (getattr(raw,"buttons",None) or ())]
    out = bool(getattr(raw, "out", False))
    result = evaluate_result(evaluate, "telegram.project_message", {
        "chat_id":chat_id, "id":message_id,
        "message":_optional_text(getattr(raw,"message",None)),
        "text":_optional_text(getattr(raw,"text",None)), "sender_id":sender_id,
        "document_mime":_optional_text(getattr(document,"mime_type",None)),
        "file_mime":_optional_text(getattr(file_info,"mime_type",None)),
        "has_photo":getattr(raw,"photo",None) is not None,
        "filename":filename, "caption":caption, "prepared_button_labels":buttons,
        "out":out, "reply_to_msg_id":reply,
    })
    return _message_dto(result, {
        "chat_id":chat_id, "id":message_id, "sender_id":sender_id,
        "filename":filename, "caption":caption, "buttons":buttons, "out":out,
        "reply_to_msg_id":reply,
    }, date=getattr(raw,"date",None))


def telegram_project_media_metadata(evaluate, *, raw):
    """Project only received display metadata; never pass bytes or provider identity."""
    document = getattr(raw, "document", None)
    file_info = getattr(raw, "file", None)
    filename = _optional_text(getattr(file_info, "name", None))
    result = evaluate_result(evaluate, "telegram.project_media_metadata", {
        "document_mime": _optional_text(getattr(document, "mime_type", None)),
        "file_mime": _optional_text(getattr(file_info, "mime_type", None)),
        "has_photo": getattr(raw, "photo", None) is not None,
        "filename": filename,
    })
    if (type(result) is not dict or set(result) != {"mime_type", "filename"}
            or not _same(result["filename"], filename)):
        raise CoreBindingError()
    return _optional_text(result["mime_type"]), filename
