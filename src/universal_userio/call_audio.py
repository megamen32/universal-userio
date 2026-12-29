"""Expose the existing private gateway archive through an owned call message."""
from contextlib import nullcontext
import json
import os
from pathlib import Path
import re
import sqlite3
import stat
import uuid
import wave
from urllib.parse import quote

ARCHIVE = Path('/var/lib/agentcall/recordings')
TRACKS = {'caller': 'Собеседник', 'assistant': 'Телефон'}
MAX_RECORDING_PCM_BYTES = 48000 * 2 * 7200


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
        metadata = path.stat()
        if not stat.S_ISREG(metadata.st_mode) or not 44 <= metadata.st_size <= 44 + MAX_RECORDING_PCM_BYTES:
            return 0
        with wave.open(str(path)) as audio:
            rate = audio.getframerate()
            if ((audio.getnchannels(), audio.getsampwidth()) != (1, 2)
                    or rate not in (8000, 12000, 16000, 24000, 32000, 44100, 48000)):
                return 0
            frames = audio.getnframes()
        if metadata.st_size != 44 + frames * 2:
            return 0
        return frames * 2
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


# REMOVE_AFTER 2027-02-21: replace the legacy Python WAV/manifest decoding and frame validation with the native archive reader;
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
        if type(rate) is not int or rate not in (8000,12000,16000,24000,32000,44100,48000):return None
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
            if path.is_symlink() or not 44 <= path.stat().st_size <= 44 + rate * 2 * 7200:
                return None
            with wave.open(str(path)) as audio:
                if (audio.getnchannels(), audio.getsampwidth(), audio.getframerate()) != (1, 2, rate):
                    return None
                count = audio.getnframes()
            if path.stat().st_size != 44 + count * 2:
                return None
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
