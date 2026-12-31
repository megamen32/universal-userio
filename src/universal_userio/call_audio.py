"""Expose the existing private gateway archive through an owned call message."""
from contextlib import nullcontext
from functools import lru_cache
import json
import os
from pathlib import Path
import re
import sqlite3
import stat
import uuid
import wave
from urllib.parse import quote

from .rust_core_binding import (
    CoreBindingError, configured_read_evaluator, evaluate_result,
    native_archive_header_reader_for,
)

ARCHIVE = Path('/var/lib/agentcall/recordings')
TRACKS = {'caller': 'Собеседник', 'assistant': 'Телефон'}
MAX_RECORDING_PCM_BYTES = 48000 * 2 * 7200
_WAV_RATES = (8000, 12000, 16000, 24000, 32000, 44100, 48000)


@lru_cache(maxsize=1)
def _archive_read_evaluator():
    # All archive entry points share the same trusted read-mode selection.
    # No per-request fallback or provider access.
    return configured_read_evaluator()


# REMOVE_AFTER 2027-02-21: drop the Python rollback policy after native archive
# reader parity and the read-mode migration. Filesystem effects stay outside it.
def _python_pcm_bytes(payload):
    rate, expected = payload["sample_rate"], payload["manifest_rate"]
    if ((payload["channels"], payload["sample_width"]) != (1, 2)
            or rate not in _WAV_RATES or (expected is not None and rate != expected)):
        return None
    maximum = MAX_RECORDING_PCM_BYTES if expected is None else expected * 2 * 7200
    if not 44 <= payload["initial_file_bytes"] <= 44 + maximum:
        return None
    return payload["frames"] * 2


def _track_pcm_bytes(path, manifest_rate=None):
    """Read only one bounded WAV header from the already selected track fd."""
    try:
        evaluate = _archive_read_evaluator()
    except (RuntimeError, ValueError):
        raise CoreBindingError() from None
    directory = os.open(path.parent, os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW)
    try:
        held_directory = os.fstat(directory)
        fd = os.open(path.name, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK, dir_fd=directory)
        with os.fdopen(fd, 'rb', buffering=0) as stream:
            before = os.fstat(stream.fileno())
            maximum = MAX_RECORDING_PCM_BYTES if manifest_rate is None else manifest_rate * 2 * 7200
            if not stat.S_ISREG(before.st_mode) or not 44 <= before.st_size <= 44 + maximum:
                return None
            if evaluate is None:  # explicit Python rollback
                with wave.open(stream) as audio:
                    pcm_bytes = _python_pcm_bytes({
                        "initial_file_bytes": before.st_size,
                        "channels": audio.getnchannels(), "sample_width": audio.getsampwidth(),
                        "sample_rate": audio.getframerate(), "frames": audio.getnframes(),
                        "manifest_rate": manifest_rate,
                    })
            else:
                reader = native_archive_header_reader_for(evaluate)
                if reader is not None:
                    # Same already-open regular descriptor. Native read never
                    # receives a path; outer directory/name rechecks stay here.
                    try:
                        result = reader(stream, manifest_rate)
                    except Exception:
                        raise CoreBindingError() from None
                else:
                    # Explicitly injected test evaluators retain their byte ABI.
                    # A genuine extension must have the companion above.
                    header = stream.read(44)
                    if len(header) != 44:
                        return None
                    result = evaluate_result(evaluate, "archive.decode_wav_header", {
                        "header": list(header), "initial_file_bytes": before.st_size,
                        "manifest_rate": manifest_rate,
                    })
                if (type(result) is not dict or set(result) != {"valid", "frames", "pcm_bytes"}
                        or type(result["valid"]) is not bool
                        or type(result["frames"]) is not int or type(result["pcm_bytes"]) is not int):
                    raise CoreBindingError()
                if not result["valid"]:
                    return None
                pcm_bytes = result["pcm_bytes"]
                if pcm_bytes < 0 or pcm_bytes != result["frames"] * 2:
                    raise CoreBindingError()
            after = os.fstat(stream.fileno())
            named = os.stat(path.name, dir_fd=directory, follow_symlinks=False)
            visible_directory = path.parent.stat(follow_symlinks=False)
            if (pcm_bytes is None or before.st_size != 44 + pcm_bytes
                    or not stat.S_ISDIR(visible_directory.st_mode)
                    or (held_directory.st_dev, held_directory.st_ino)
                    != (visible_directory.st_dev, visible_directory.st_ino)
                    or not stat.S_ISREG(named.st_mode)
                    or (before.st_dev, before.st_ino, before.st_size, before.st_mtime_ns)
                    != (after.st_dev, after.st_ino, after.st_size, after.st_mtime_ns)
                    or (after.st_dev, after.st_ino, after.st_size, after.st_mtime_ns)
                    != (named.st_dev, named.st_ino, named.st_size, named.st_mtime_ns)):
                return None
            return pcm_bytes
    finally:
        os.close(directory)


def recording_host():
    value = os.environ.get('USERIO_ARCHIVE_RECORDING_HOST', 'server-44')
    if not re.fullmatch(r'[a-zA-Z0-9.-]+', value):
        raise ValueError('configured recording host required')
    return value


def archive_for(conversation):
    return ARCHIVE


def recorded_track_bytes(call_id, track='caller', root=None):
    """Return validated raw PCM bytes for one archived track, or zero."""
    if track not in TRACKS:
        return 0
    try:
        call_id = str(uuid.UUID(str(call_id)))
        folder = (root or ARCHIVE) / call_id
        path = folder / (track + '.wav')
        if folder.is_symlink() or path.is_symlink():
            return 0
        return _track_pcm_bytes(path) or 0
    except (OSError, ValueError, TypeError, wave.Error):
        return 0


def _unique_pairs(pairs):
    value = {}
    for key, item in pairs:
        if key in value:
            raise ValueError('duplicate receipt key')
        value[key] = item
    return value


def _owned_archive_receipt(folder, conversation, message, user_id, call_id, binding):
    """Legacy audio stays compatible; new push receipts are tenant-bound."""
    path = folder / 'reserve-source.json'
    try:
        metadata = path.lstat()
    except FileNotFoundError:
        # Reserve imports always carry a source receipt. A committed v1 DB
        # binding also blocks native-looking aliases of this same UUID.
        return binding is None and message.get('message_id') != 'agentcall-archive-' + call_id
    if not stat.S_ISREG(metadata.st_mode) or not 0 < metadata.st_size <= 8192:
        return False
    fd = os.open(path, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK)
    with os.fdopen(fd, 'rb') as stream:
        info = os.fstat(stream.fileno())
        if not stat.S_ISREG(info.st_mode) or not 0 < info.st_size <= 8192:
            return False
        raw = stream.read(8193)
        if len(raw) != info.st_size:
            return False
        receipt = json.loads(raw, object_pairs_hook=_unique_pairs)
    if (not isinstance(receipt, dict) or receipt.get('host') not in {recording_host(), 'server-44'}
            or not isinstance(receipt.get('fingerprint'), str)
            or re.fullmatch(r'[0-9a-f]{64}', receipt['fingerprint']) is None):
        return False
    if set(receipt) == {'host', 'fingerprint'}:
        # The existing SSH importer has this exact historical format. Do not
        # reinterpret old imports or a malformed newer receipt as a new grant.
        return binding is None
    return (binding is not None
            and all(receipt.get(key) == value for key, value in binding.items())
            and set(receipt) == {'schema', 'host', 'user_id', 'account_ref', 'peer_ref',
                             'call_id', 'fingerprint', 'bytes', 'published'}
            and receipt['schema'] == 'phone-archive-v1' and receipt['published'] is True
            and type(receipt['bytes']) is int and 0 <= receipt['bytes'] <= 512 * 1024**2
            and isinstance(user_id, str) and bool(user_id) and receipt['user_id'] == user_id
            and conversation.get('source') == 'phone'
            and receipt['account_ref'] == conversation.get('account_ref')
            and receipt['peer_ref'] == conversation.get('peer_id')
            and receipt['call_id'] == call_id and message.get('message_id') == 'agentcall-archive-' + call_id
            and message.get('direction') == 'system' and message.get('body') == 'Звонок завершён')


def recording(conversation, message, root=None, *, user_id=None, store=None):
    """Read only audio published for the authenticated tenant's owned message."""
    from .agentcall_archive_ownership import lookup
    try:
        call_id = str(uuid.UUID(str(message['sender'])))
        folder = (root or archive_for(conversation)) / call_id
        # Serialize the DB claim check and filesystem validation with archive
        # publication. An unclaimed legacy read cannot cross a new commit.
        with store._lock if store is not None else nullcontext():
            if folder.is_symlink():
                return None
            binding = lookup(store, call_id) if store is not None else None
            from .matrix_archive_history import EVENT_PREFIX, verified_history_binding
            if (str(message.get('message_id', '')).startswith(EVENT_PREFIX)
                    and not verified_history_binding(conversation, message, user_id=user_id,
                        store=store, root=root or archive_for(conversation))):
                return None
            if not _owned_archive_receipt(folder, conversation, message, user_id, call_id, binding):
                return None
            return _recording(conversation, message, root)
    except (OSError, ValueError, KeyError, TypeError, RecursionError, sqlite3.Error):
        return None


def validate_completed_recording(conversation, message, root):
    """Internal structural check for staged archive intake, not audio readback.

    The receiver already validates its independent authorization and receipt.
    This function never exposes transcript/track paths and must not serve a
    caller's audio request before receipt publication.
    """
    result = _recording(conversation, message, root)
    return bool(result and result['complete'])


# REMOVE_AFTER 2027-02-21: replace the legacy Python WAV/manifest decoding with the native archive reader;
# keep owned-recording authorization, old receipt compatibility and authenticated media presentation.
def _recording(conversation, message, root=None):
    if (conversation.get('source') not in {'phone','telegram'} and not str(conversation.get('source', '')).startswith('matrix:')
            or message.get('source') != conversation.get('source')
            or message.get('conversation_id') != conversation.get('id')):
        return None
    try:
        call_id = str(uuid.UUID(str(message['sender'])))
        folder = (root or archive_for(conversation)) / call_id
        if folder.is_symlink():
            return None
        manifest = folder / 'manifest.json'
        if manifest.is_symlink() or manifest.stat().st_size > 65536:
            return None
        data = json.loads(manifest.read_text())
        if not isinstance(data, dict) or not isinstance(data.get('peerFields'), dict):
            return None
        peer = data.get('peerFields', {})
        if (data.get('callId') != call_id or not conversation.get('account_ref')
                or peer.get('accountRef') != conversation['account_ref']
                or peer.get('peerRef', '') != conversation.get('peer_id', '')):
            return None
        tracks = []
        frames = []
        rate=data.get('sampleRate',8000)
        if type(rate) is not int or rate not in _WAV_RATES:return None
        transcript = {}
        transcript_path = folder / 'live-transcript.json'
        if transcript_path.is_file() and not transcript_path.is_symlink() and transcript_path.stat().st_size <= 131072:
            transcript = json.loads(transcript_path.read_text())
            if not isinstance(transcript, dict): transcript = {}
        final_path = folder / 'transcript.json'
        if final_path.is_file() and not final_path.is_symlink() and final_path.stat().st_size <= 131072:
            final = json.loads(final_path.read_text())
            if isinstance(final, dict) and final.get('callId') == call_id and isinstance(final.get('tracks'), dict):
                for name in TRACKS:
                    track = final['tracks'].get(name, {})
                    segments = track.get('segments', []) if isinstance(track, dict) else []
                    text = '\n'.join(s['text'] for s in segments if isinstance(s, dict) and isinstance(s.get('text'), str))
                    if text: transcript[name] = text
        for name, label in TRACKS.items():
            if name == 'assistant' and conversation.get('source') != 'phone': label = 'ИИ'
            path = folder / (name + '.wav')
            if path.is_symlink():
                return None
            pcm_bytes = _track_pcm_bytes(path, rate)
            if pcm_bytes is None:
                return None
            count = pcm_bytes // 2
            frames.append(count)
            base = f"/v1/conversations/{quote(conversation['id'], safe='')}/call-audio/{quote(message['message_id'], safe='')}"
            tracks.append({'name': name, 'label': label, 'url': base + '/' + name,
                           'duration': count / rate,
                           'transcript': transcript.get(name, '') if isinstance(transcript.get(name, ''), str) else ''})
        return {'complete': data.get('complete') is True and frames[0] == frames[1],
                'duration': max(frames) / rate, 'tracks': tracks}
    except (OSError, ValueError, KeyError, TypeError, wave.Error):
        return None


def enrich(conversation, *, user_id=None, store=None):
    if conversation and (conversation.get('source') in {'phone','telegram'} or str(conversation.get('source', '')).startswith('matrix:')):
        for message in conversation.get('messages', []):
            from .matrix_archive_history import EVENT_PREFIX, BODY
            archive_event = (str(message.get('message_id','')).startswith(EVENT_PREFIX)
                             and message.get('body') == BODY)
            if message.get('direction') == 'system' and (message.get('body', '').startswith('Звонок завершён') or archive_event):
                audio = recording(conversation, dict(message, conversation_id=conversation['id']), user_id=user_id, store=store)
                if audio:
                    message['call_audio'] = audio
    return conversation


def byte_range(value, size):
    if not value:
        return 0, size - 1, 200
    match = re.fullmatch(r'bytes=(\d*)-(\d*)', value)
    if not match or not any(match.groups()):
        raise ValueError('invalid range')
    start, end = match.groups()
    if not start:
        if int(end) <= 0:
            raise ValueError('invalid suffix')
        return max(0, size - int(end)), size - 1, 206
    start = int(start)
    end = min(int(end), size - 1) if end else size - 1
    if start >= size or end < start:
        raise ValueError('unsatisfiable range')
    return start, end, 206
