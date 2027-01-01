"""Bounded MCP delivery and document extraction for user-requested media."""
from __future__ import annotations

import base64
import hashlib
import os
from pathlib import Path, PurePath
import subprocess
import threading

from .ocr_task import Completed, Unknown, configuration, run_ocr
from .contracts import ChannelFile
from .error_formatting import ToolValidationError

from .limits import Limits, limits_from_sources
from .rust_core_binding import CoreBindingError, evaluate_result, store_read_evaluator
_OCR_SLOT = threading.BoundedSemaphore(1)


def _runtime_limits(store=None):
    # File caps are process-wide; retain the same environment-only policy.
    # The owning store carries the registry's frozen native selection.
    return limits_from_sources(os.environ, evaluator=store_read_evaluator(store))


def max_mcp_file_bytes(*, store=None):
    return _runtime_limits(store).mcp_file_bytes


# REMOVE_AFTER 2027-02-28: replace Python indexed file cache/projection with Rust file resource boundary and equivalent authorization recheck.
def indexed_download(store, principal, channel, provider_ref, attachment_index, download, include_images):
    """Index only an unchanged, locally owned attachment after its authorized download."""
    from .search import normalize
    user_id = principal.user_id

    refs = list(dict.fromkeys((provider_ref, channel + ':' + provider_ref)))
    def lookup():
        for ref in refs:
            row = store._connection.execute('''SELECT a.*, m.rowid AS message_rowid, a.rowid AS attachment_rowid,
                m.conversation_id, c.account_ref
                FROM message_attachments a JOIN messages m ON m.user_id=a.user_id
                AND m.source=a.source AND m.message_id=a.message_id
                JOIN conversations c ON c.user_id=m.user_id AND c.id=m.conversation_id
                WHERE a.user_id=? AND a.source=? AND a.message_id=? AND a.idx=?
                AND m.deleted_at IS NULL''', (user_id, channel, ref, attachment_index)).fetchone()
            if row is not None:
                return tuple(row)
        return None

    with store._lock, store._connection:
        before = lookup()
        if before:
            key = (user_id, channel, before[2], attachment_index)
            store._connection.execute('INSERT OR IGNORE INTO attachment_search_revision(user_id,source,message_id,idx) VALUES(?,?,?,?)', key)
            version = store._connection.execute('SELECT revision FROM attachment_search_revision WHERE user_id=? AND source=? AND message_id=? AND idx=?', key).fetchone()[0]
    file = download()
    metadata, blocks = mcp_attachment(file, include_images=include_images,
                                      limits=_runtime_limits(store), evaluator=store_read_evaluator(store))
    if before and metadata.get('extraction') in {'oar-ocr', 'mesh-ocr', 'external-ocr', 'firecrawl-anydoc', 'utf8'} and metadata.get('text'):
        metadata['search_index'] = 'skipped_concurrent_change'
        with store._lock, store._connection:
            # Acquire SQLite's write lock before rechecking to close the download/update race.
            store._connection.execute('UPDATE attachment_search_text SET text=text WHERE 0')
            current = store._connection.execute('SELECT revision FROM attachment_search_revision WHERE user_id=? AND source=? AND message_id=? AND idx=?', key).fetchone()[0]
            authorized = (store.capability_enabled('read', user_id=user_id)
                          and store.capability_enabled('download', user_id=user_id)
                          and (principal.token_id is None or store.authenticate_token_id(principal.token_id) == principal))
            if authorized and before[-1]:
                account = store._connection.execute('SELECT enabled,can_read FROM provider_accounts WHERE user_id=? AND id=?', (user_id, before[-1])).fetchone()
                authorized = bool(account and account['enabled'] and account['can_read'])
            if authorized and principal.messenger_grants is not None:
                from .scoped_permissions import enforce
                try:
                    enforce(store, principal, 'userio.channels.download', {'file_ref': channel + ':' + before[2]})
                except (PermissionError, ValueError, KeyError):
                    authorized = False
            if current == version and lookup() == before and authorized:
                ref = before[2]
                store._connection.execute('DELETE FROM attachment_search_text WHERE user_id=? AND source=? AND message_id=? AND idx=?', (user_id, channel, ref, attachment_index))
                store._connection.execute('INSERT INTO attachment_search_text(user_id,source,message_id,idx,text) VALUES(?,?,?,?,?)', (user_id, channel, ref, attachment_index, normalize(metadata['text'])))
                metadata['search_index'] = 'indexed'
    return metadata, blocks
_TEXT_TYPES = {"text/plain", "text/markdown", "text/html", "text/xml", "application/json", "application/xml"}
_TEXT_SUFFIXES = {".txt", ".md", ".markdown", ".rst", ".json", ".xml", ".html", ".htm",
                  ".log", ".srt", ".vtt", ".ass", ".yaml", ".yml", ".ini", ".conf",
                  ".toml", ".py", ".js", ".ts", ".sh", ".bat", ".sql"}
_IMAGE_TYPES = {"image/png", "image/jpeg", "image/webp", "image/gif"}
_VIDEO_TYPES = {"video/mp4", "video/quicktime", "video/webm", "video/x-matroska"}
_DOCUMENT_TYPES = {
    "application/pdf", "application/rtf", "text/rtf", "application/msword",
    "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
    "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
    "application/vnd.openxmlformats-officedocument.presentationml.presentation",
    "application/vnd.oasis.opendocument.text", "application/vnd.oasis.opendocument.spreadsheet",
    "application/vnd.oasis.opendocument.presentation", "application/epub+zip", "text/csv",
}


_VIDEO_SUFFIXES = {".mp4", ".mov", ".webm", ".mkv"}
_DOCUMENT_SUFFIXES = {
    ".pdf", ".doc", ".docx", ".docm", ".xls", ".xlsx", ".xlsm", ".xlsb",
    ".ppt", ".pptx", ".pptm", ".pps", ".ppsx", ".ppsm", ".pot", ".odt", ".ods", ".odp",
    ".rtf", ".epub", ".csv", ".tsv",
}


def _presentation(mime, suffix, *, evaluator=None):
    # Independent flags, not a single media kind: a MIME/suffix mismatch can
    # select text extraction while still requiring image/video binary opt-out.
    if evaluator is not None:
        result = evaluate_result(evaluator, "attachment.presentation", {"mime":mime, "suffix":suffix})
        if (type(result) is not dict or set(result) != {"image", "video", "text", "document"}
                or any(type(value) is not bool for value in result.values())):
            raise CoreBindingError()
        # Independent effect fence: a broken selection must never expose
        # media bytes when the existing MIME/suffix opt-out applies.
        if (result["image"] != (mime in _IMAGE_TYPES)
                or result["video"] != (mime in _VIDEO_TYPES or suffix in _VIDEO_SUFFIXES)):
            raise CoreBindingError()
        return result
    # REMOVE_AFTER 2027-02-28: retire Python presentation classification after
    # compiled MCP attachment parity and selected core cutover.
    return {
        "image":mime in _IMAGE_TYPES,
        "video":mime in _VIDEO_TYPES or suffix in _VIDEO_SUFFIXES,
        "text":mime in _TEXT_TYPES or suffix in _TEXT_SUFFIXES,
        "document":mime in _DOCUMENT_TYPES or suffix in _DOCUMENT_SUFFIXES,
    }


def _extract_anydoc(data: bytes, filename: str) -> str:
    import anydoc

    suffix = PurePath(filename).suffix.lower().lstrip(".")
    # AnyDoc detects content signatures. CSV is the supported signature-less
    # format, so provide its extension when Telegram supplied a filename.
    if suffix in {"csv", "tsv"}:
        return str(anydoc.to_markdown_bytes(data, suffix) or "")
    return str(anydoc.to_markdown_bytes(data) or "")


def _ffmpeg_output(args: list[str], data: bytes, *, timeout: int, output_limit: int) -> bytes:
    result = subprocess.run(args, input=data, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL,
                            timeout=timeout, check=False)
    if result.returncode or not result.stdout or len(result.stdout) > output_limit:
        raise ValueError("video_media_unavailable")
    return result.stdout


def _video_blocks(data: bytes, *, include_images: bool) -> tuple[dict, list[dict]]:
    prefix = ["ffprobe", "-v", "error", "-protocol_whitelist", "pipe,crypto,data",
              "-show_entries", "format=duration", "-of", "default=noprint_wrappers=1:nokey=1", "-i", "pipe:0"]
    try:
        info = subprocess.run(prefix, input=data, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL,
                              timeout=10, check=False)
    except (OSError, subprocess.TimeoutExpired) as error:
        return {"frames": [], "frame_count": 0, "transcription_status": "unavailable",
                "media_status": "unavailable", "processing_error": type(error).__name__}, []
    try:
        duration = float(info.stdout.decode("ascii").strip())
    except (ValueError, UnicodeDecodeError):
        raise ValueError("invalid_video_duration") from None
    if info.returncode or not 0 < duration <= 3600:
        raise ValueError("video_duration_out_of_range")

    blocks: list[dict] = []
    frames: list[dict] = []
    for index in (range(4) if include_images else ()):
        # Sample the middle of each quarter, covering the opening through the end.
        at = duration * (index + 0.5) / 4
        command = ["ffmpeg", "-nostdin", "-hide_banner", "-loglevel", "error",
                   "-protocol_whitelist", "pipe,crypto,data", "-i", "pipe:0", "-ss", f"{at:.3f}",
                   "-frames:v", "1", "-vf", "scale='min(768,iw)':-2", "-f", "image2pipe",
                   "-vcodec", "mjpeg", "-q:v", "7", "pipe:1"]
        try:
            frame = _ffmpeg_output(command, data, timeout=12, output_limit=512 * 1024)
        except (OSError, subprocess.TimeoutExpired, ValueError):
            continue
        frames.append({"time_seconds": round(at, 2), "bytes": len(frame)})
        blocks.append({"type": "image", "data": base64.b64encode(frame).decode("ascii"),
                       "mimeType": "image/jpeg"})
    result = {"frames": frames, "frame_count": len(frames), "duration_seconds": round(duration, 2)}
    try:
        audio = _ffmpeg_output(["ffmpeg", "-nostdin", "-hide_banner", "-loglevel", "error",
            "-protocol_whitelist", "pipe,crypto,data", "-i", "pipe:0", "-vn", "-ac", "1", "-ar", "16000",
            "-t", "600", "-f", "wav", "pipe:1"], data, timeout=30, output_limit=20 * 1024 * 1024)
        from .messenger_max_media import transcribe
        transcript = transcribe(audio, "audio/wav", filename="video-audio.wav")
        text = str(transcript.get("transcript") or "")
        result["transcription_status"] = "completed" if text else "empty"
        result["transcription_partial"] = duration > 600 or bool(transcript.get("partial"))
        if text:
            heading = "Расшифровка первых 10 минут видео:" if duration > 600 else "Расшифровка видео:"
            blocks.insert(0, {"type": "text", "text": heading + "\n" + text})
    except (OSError, subprocess.TimeoutExpired, ValueError) as error:
        result["transcription_status"] = "unavailable"
        result["transcription_error"] = type(error).__name__
    return result, blocks


# REMOVE_AFTER 2027-02-28: move MCP attachment presentation to bounded Rust worker; preserve exact download and extraction limits.
def mcp_attachment(file: ChannelFile, *, include_images: bool = True, limits: Limits | None = None, evaluator=None) -> tuple[dict, list[dict]]:
    limits = limits or _runtime_limits()
    """Return extracted text and MCP media blocks without exceeding byte caps."""
    if type(include_images) is not bool:
        raise ValueError("include_images_must_be_boolean")
    data = file.data
    mime = str(file.content_type or "application/octet-stream").split(";", 1)[0].lower()
    filename = str(file.filename or "attachment")[:256]
    if not isinstance(data, bytes) or not data:
        raise ValueError("attachment_empty")
    if len(data) > limits.mcp_file_bytes:
        raise ToolValidationError(
            "file_ref", f"an attachment within MAX_MCP_FILE_BYTES={limits.mcp_file_bytes} bytes",
        )

    suffix = PurePath(filename).suffix.lower()
    is_pdf = mime == "application/pdf" or suffix == ".pdf"
    is_rtf = mime in {"application/rtf", "text/rtf"} or suffix == ".rtf"
    if is_pdf and not data.startswith(b"%PDF-"):
        raise ValueError("invalid_pdf_signature")
    if is_rtf and not data.lstrip().startswith(b"{\\rtf"):
        raise ValueError("invalid_rtf_signature")

    presentation = _presentation(mime, suffix, evaluator=evaluator)
    is_image, is_video, is_text, is_document = (
        presentation["image"], presentation["video"], presentation["text"], presentation["document"])
    if not (is_image or is_video or is_text or is_document):
        raise ValueError("unsupported_mcp_document_type")

    sha256 = hashlib.sha256(data).hexdigest()
    metadata = {"filename": filename, "content_type": mime, "size": len(data),
                "sha256": sha256, "delivery": "embedded_resource"}
    blocks: list[dict] = []

    if is_text:
        extracted = data.decode("utf-8-sig", errors="replace")
        truncated = len(extracted) > limits.ocr_output_chars
        extracted = extracted[:limits.ocr_output_chars]
        metadata.update(text=extracted, text_truncated=truncated, extraction="utf8")
        blocks.append({"type": "text", "text": f"Содержимое {filename} (SHA-256 {sha256}):\n{extracted}"})
    elif is_image:
        config = configuration(os.environ, Path.home() / ".local/share/mesh-core/run/core.sock")
        result = run_ocr(config, data, mime, _OCR_SLOT)
        if isinstance(result, Completed):
            extracted = result.text
            if result.served_by:
                metadata["served_by"] = result.served_by
            metadata.update(text=extracted[:limits.ocr_output_chars],
                            text_truncated=len(extracted) > limits.ocr_output_chars,
                            extraction=result.extraction)
            if extracted:
                blocks.append({"type": "text", "text": f"Текст изображения {filename} (SHA-256 {sha256}):\n{extracted[:limits.ocr_output_chars]}"})
        elif isinstance(result, Unknown):
            metadata.update(extraction="unavailable", extraction_error="mesh_outcome_unknown", mesh_task_id=result.task_id)
        else:
            metadata.update(extraction="unavailable", extraction_error="ocr_unavailable")
    elif is_video:
        video, video_blocks = _video_blocks(data, include_images=include_images)
        metadata.update(extraction="ffmpeg+userio-whisper", **video)
        blocks.extend(video_blocks)
    elif is_document:
        try:
            extracted = _extract_anydoc(data, filename)
            truncated = len(extracted) > limits.ocr_output_chars
            extracted = extracted[:limits.ocr_output_chars]
            metadata.update(text=extracted, text_truncated=truncated, extraction="firecrawl-anydoc")
            if extracted:
                blocks.append({"type": "text", "text": f"Текст документа {filename} (SHA-256 {sha256}):\n{extracted}"})
        except Exception as error:
            # Keep the original file available to a vision-capable MCP client;
            # expose only the converter error class, never a local path.
            metadata.update(extraction="unavailable", extraction_error=type(error).__name__)

    include_binary = not is_image and not is_video or include_images
    if include_binary:
        encoded = base64.b64encode(data).decode("ascii")
        if is_image:
            blocks.append({"type": "image", "data": encoded, "mimeType": mime})
        blocks.append({"type": "resource", "resource": {"uri": "userio://attachment/" + sha256,
            "mimeType": mime, "blob": encoded}})
    else:
        metadata["delivery"] = "text_only"
    return metadata, blocks
