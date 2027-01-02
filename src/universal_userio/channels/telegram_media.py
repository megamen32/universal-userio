"""Describe native Telegram media at the UserIO provider boundary."""
from __future__ import annotations

from dataclasses import dataclass
from typing import Any


@dataclass(frozen=True)
class MediaDescriptor:
    """Media type and cheap pre-download limits for one incoming attachment."""
    kind: str
    mime_type: str
    size_bytes: int | None = None
    duration_seconds: float | None = None
    emoji: str | None = None
    file_name: str | None = None
    document_id: str | None = None


def describe_media(message: Any) -> MediaDescriptor | None:
    """Describe Telegram media, including retrievable ordinary documents."""
    document = getattr(message, 'document', None)
    file = getattr(message, 'file', None)
    mime = getattr(document, 'mime_type', None) or getattr(file, 'mime_type', None) or ''
    emoji = None
    if getattr(message, 'sticker', None):
        kind = 'sticker'
        emoji = next((getattr(a, 'alt', '') for a in getattr(document,'attributes',[])
                      if getattr(a,'alt',None)), None)
    elif getattr(message, 'photo', None):
        kind, mime = 'image', 'image/jpeg'
    elif getattr(message, 'voice', None):
        kind, mime = 'voice', mime or 'audio/ogg'
    elif getattr(message, 'video', None) or getattr(message, 'video_note', None) or mime.startswith('video/'):
        kind, mime = 'video', mime or 'video/mp4'
    elif mime.startswith('image/'):
        kind = 'image'
    elif mime.startswith('audio/'):
        kind = 'audio'
    elif document is not None:
        kind = 'document'
    else:
        return None
    size = getattr(document, 'size', None) or getattr(file, 'size', None)
    duration = getattr(file, 'duration', None)
    file_name = getattr(file, 'name', None)
    if not file_name:
        file_name = next(
            (
                getattr(attribute, 'file_name', None)
                for attribute in getattr(document, 'attributes', [])
                if getattr(attribute, 'file_name', None)
            ),
            None,
        )
    document_id = getattr(document, 'id', None)
    return MediaDescriptor(
        kind=kind,
        mime_type=mime,
        size_bytes=size if isinstance(size, int) else None,
        duration_seconds=float(duration) if isinstance(duration, (float, int)) else None,
        emoji=emoji,
        file_name=str(file_name) if file_name else None,
        document_id=str(document_id) if document_id is not None else None,
    )

def _metadata_text(value: Any, limit: int) -> str | None:
    if (not isinstance(value, str) or not 0 < len(value) <= limit
            or any(ord(char) < 32 or ord(char) == 127 for char in value)):
        return None
    return value


def session_event_attachments(message: dict[str, Any]) -> list[dict[str, Any]]:
    """Project the session host's non-voice media DTO without reading payloads.

    The provider's media handle is short-lived and account-epoch scoped.
    Store only its stable native media identity and descriptive metadata;
    the existing authorized message download resolves a fresh handle if needed.
    """
    explicit = message.get('attachments')
    if isinstance(explicit, list) and explicit:
        return explicit
    if explicit is not None and not isinstance(explicit, list):
        return []  # malformed explicit attachment input was already ignored

    media = message.get('media')
    if not isinstance(media, dict) or media.get('kind') not in ('document', 'video', 'photo'):
        return []
    # Current DTOs explicitly say whether media exists. Older session hosts
    # supplied a kind and an opaque handle only; do not infer media from text.
    handle = media.get('media_handle')
    legacy_present = ('present' not in media and isinstance(handle, str) and bool(handle))
    if media.get('present') is not True and not legacy_present:
        return []

    kind = media['kind']
    attachment: dict[str, Any] = {'kind': kind}
    mime = _metadata_text(media.get('mime_type') or media.get('content_type'), 128)
    if mime:
        attachment['content_type'] = mime
    name = _metadata_text(media.get('file_name') or media.get('filename'), 1024)
    if name and '/' not in name and '\\' not in name:
        attachment['filename'] = name
    size = media.get('size')
    if type(size) is int and 0 <= size < 2**63:
        attachment['size'] = size
    media_id = media.get('id')
    if type(media_id) is int and -(2**63) <= media_id < 2**63 and media_id != 0:
        identity_kind = 'photo' if kind == 'photo' else 'document'
        attachment['provider_media_id'] = f'{identity_kind}:{media_id}'
    return [attachment]
