"""Import a completed, explicitly scoped server-44 archive into UserIO.

No provider call or network fetch. The existing message store and archive
readback remain the authority. New data is staged privately and installed by
Linux atomic no-replace rename. Retrying only the same content fingerprint
can reconcile the same stable message without copying the archive again.
"""
from dataclasses import replace
import ctypes
import errno
import math
import os
from pathlib import Path
import shutil
import stat
import tempfile
import threading
import time

from . import call_audio
from .adapters import inbox_message_from_envelope
from .agentcall_archive_ingress import archive_message
from .agentcall_archive_mount import read_mountinfo, verified_mount
from .agentcall_archive_wire import (NODE, SCOPE, FILE_NAMES, authorize_descriptor, canonical,
    call_uuid, directory, inspect_members, is_account, is_peer, make_frame, read_header,
    read_json, receive_members, total_bytes, validate_descriptor, with_fingerprint)

RECEIPT = 'reserve-source.json'
MAX_ARCHIVES = 10000
DISK_BUDGET = 5 * 1024**3
FREE_RESERVE = 20 * 1024**3


class ArchiveConflict(ValueError):
    """A pre-existing archive/receipt cannot be replaced."""


def fsync_directory(path):
    with directory(path) as fd:
        os.fsync(fd)


def install_noreplace(staged, destination):
    """Do not replace even an empty foreign directory created in a race."""
    libc = ctypes.CDLL(None, use_errno=True)
    rename = getattr(libc, 'renameat2', None)
    if rename is None:
        raise OSError('atomic no-replace rename unavailable')
    rename.argtypes = (ctypes.c_int, ctypes.c_char_p, ctypes.c_int, ctypes.c_char_p, ctypes.c_uint)
    rename.restype = ctypes.c_int
    if rename(-100, os.fsencode(staged), -100, os.fsencode(destination), 1):
        if ctypes.get_errno() in {errno.EEXIST, errno.ENOTEMPTY}:
            raise ArchiveConflict('archive collision')
        raise OSError('atomic archive install unavailable')


def validate_recording(folder, descriptor):
    manifest = read_json(folder, 'manifest.json', 65536)
    transcript = read_json(folder, 'transcript.json')
    job = read_json(folder, 'transcription-job.json')
    call_id = descriptor['call_id']
    if (not all(isinstance(value, dict) and value.get('callId') == call_id
                for value in (manifest, transcript, job)) or manifest.get('complete') is not True
            or job.get('status') != 'COMPLETE' or not isinstance(transcript.get('tracks'), dict)
            or not isinstance(manifest.get('peerFields'), dict) or not isinstance(manifest.get('finishedAt'), str)):
        raise ValueError('archive not complete or identity mismatch')
    envelope = archive_message({'call_id': call_id, 'manifest': manifest}, descriptor['account_ref'])
    if (envelope['peer_id'] != descriptor['peer_ref'] or not math.isfinite(envelope['received_at'])
            or not 0 < envelope['received_at'] <= time.time() + 300):
        raise ValueError('archive peer or timestamp mismatch')
    conv = {'id': 'archive-check', 'source': 'phone', 'account_ref': descriptor['account_ref'],
            'peer_id': descriptor['peer_ref']}
    audio = call_audio.recording(conv, dict(envelope, conversation_id=conv['id']), root=folder.parent)
    if not audio or not audio['complete']:
        raise ValueError('invalid completed archive audio')
    return replace(inbox_message_from_envelope(envelope, received_at=time.time()), reconciliation=True)


def prepare_frame(call_id, account_ref, peer_ref, *, root=None):
    """Compatible producer on reserve host: no transport destination or secrets.

    The worker supplies an explicitly selected canonical UUID under the fixed
    archive root. This helper returns descriptor, HTTP length and byte iterator.
    It must be called only by the authorized reserve service, not a public API.
    """
    call_uuid(call_id)
    if not is_account(account_ref) or not is_peer(peer_ref):
        raise ValueError('explicit archive account/peer required')
    folder = Path(root if root is not None else call_audio.ARCHIVE) / call_id
    descriptor = validate_descriptor(with_fingerprint({'version': 1, 'source_node': NODE,
        'call_id': call_id, 'account_ref': account_ref, 'peer_ref': peer_ref,
        'files': inspect_members(folder)}))
    validate_recording(folder, descriptor)
    return descriptor, 4 + len(canonical(descriptor)) + total_bytes(descriptor), make_frame(folder, descriptor)


def receipt_for(entry, descriptor, published=False):
    return {'schema': SCOPE, 'host': NODE, 'user_id': entry['user_id'],
            'account_ref': descriptor['account_ref'], 'peer_ref': descriptor['peer_ref'],
            'call_id': descriptor['call_id'], 'fingerprint': descriptor['fingerprint'],
            'bytes': total_bytes(descriptor), 'published': published}


def read_existing(folder, entry, descriptor, *, verify_files=True):
    try:
        receipt = read_json(folder, RECEIPT, 8192)
        if (not isinstance(receipt, dict) or type(receipt.get('published')) is not bool
                or receipt != receipt_for(entry, descriptor, receipt['published'])
                or (verify_files and inspect_members(folder) != descriptor['files'])):
            raise ArchiveConflict('archive collision')
        return receipt
    except (OSError, KeyError, TypeError, ValueError):
        raise ArchiveConflict('archive collision') from None


def commit_receipt(folder, receipt):
    # The staging folder is exclusively owned. After rename, the receipt is
    # updated under the receiver lock. Never follow a pending symlink.
    target = folder / RECEIPT
    fd, temp = tempfile.mkstemp(prefix='.receipt-', dir=folder)
    try:
        with os.fdopen(fd, 'wb') as output:
            output.write(canonical(receipt))
            output.flush()
            os.fsync(output.fileno())
        os.replace(temp, target)
        fsync_directory(folder)
    finally:
        if os.path.exists(temp):
            os.unlink(temp)


def account_allowed(store, entry):
    user, account = entry['user_id'], entry['account_ref']
    owned = next((a for a in store.accounts(user_id=user) if a['id'] == account), None)
    if (store.user(user) is None or not owned or owned['provider'] != 'phone' or not owned['enabled']
            or 'read' not in owned['capabilities'] or not store.route_allowed(user_id=user, source='phone', route_id='phone')):
        raise PermissionError('archive account denied')
    try:
        if store.ingress_user(source='phone', account_id=account) != user:
            raise PermissionError('archive account denied')
    except ValueError:
        raise PermissionError('archive account denied') from None


def owned_message(store, entry, message):
    """Check an existing receipt by stable identity, never rewrite another row."""
    user, account = entry['user_id'], entry['account_ref']
    key = f'phone:{account}:{message.peer_id}'
    cid = store.conversation_id_for_key(key, user_id=user, account_ref=account)
    expected = {'source': 'phone', 'account_ref': account, 'peer_id': message.peer_id}
    if cid:
        conv = store.conversation_identity(cid, user_id=user)
        if not conv or any(conv.get(k) != v for k, v in expected.items()):
            raise ArchiveConflict('conversation identity collision')
    prior = store.message(message.message_id, source='phone', user_id=user, text_limit=128)
    if prior is not None:
        if (cid is None or prior['conversation_id'] != cid or prior['sender'] != message.sender
                or prior['body'] != message.body or prior['direction'] != 'system'
                or prior['received_at'] != message.received_at):
            raise ArchiveConflict('inbox receipt collision')
        return True
    # A deleted message must not be resurrected on repeat. The existing store
    # intentionally hides such rows from message(); inspect identity only.
    with store._lock:
        row = store._connection.execute('SELECT 1 FROM messages WHERE user_id=? AND source=? AND message_id=?',
                                        (user, 'phone', message.message_id)).fetchone()
    if row is not None:
        raise ArchiveConflict('inbox receipt collision')
    return False


def authorize_publish(service, entry, message):
    store = service._store
    account_allowed(store, entry)
    if store.policy_for(message, fallback_route_id='phone', user_id=entry['user_id']).route_id != 'phone':
        raise PermissionError('archive route denied')
    return owned_message(store, entry, message)


def publish_once(service, entry, message):
    if not authorize_publish(service, entry, message):
        service.receive(message, route_id='phone', user_id=entry['user_id'], account_ref=entry['account_ref'], passive=True)
    if not owned_message(service._store, entry, message):
        raise OSError('inbox receipt unavailable')


def ensure_budget(root, incoming):
    used, count = 0, 0
    with os.scandir(root) as children:
        for index, child in enumerate(children):
            if index >= MAX_ARCHIVES:
                raise OSError('archive directory budget exceeded')
            if not child.is_dir(follow_symlinks=False):
                continue
            path = Path(child.path)
            if not os.path.lexists(path / RECEIPT):
                continue
            count += 1
            # Count legacy reserve imports too, using bounded regular members.
            with directory(path) as fd:
                for name in FILE_NAMES:
                    info = os.stat(name, dir_fd=fd, follow_symlinks=False)
                    if not stat.S_ISREG(info.st_mode):
                        raise OSError('invalid reserve archive budget entry')
                    used += info.st_size
            if used > DISK_BUDGET:
                raise OSError('archive disk budget exceeded')
    if count >= MAX_ARCHIVES or used + incoming > DISK_BUDGET or shutil.disk_usage(root).free < FREE_RESERVE + incoming:
        raise OSError('archive disk reserve unavailable')


class ArchivePushReceiver:
    def __init__(self, service, root=None):
        self.service = service
        self.root = Path(root if root is not None else call_audio.ARCHIVE)
        self.lock = threading.Lock()
        self.mountpoint = os.environ.get('USERIO_ARCHIVE_PUSH_MOUNT', '')

    def _mount(self):
        return verified_mount(self.root, self.mountpoint, read_mountinfo())

    def _same_mount(self, original):
        if self._mount() != original:
            raise OSError('archive mount identity changed')

    def accept(self, entry, stream, length):
        # One bounded transfer at a time; no DB lock while reading network body.
        if not self.lock.acquire(blocking=False):
            raise OSError('archive receiver busy')
        try:
            return self._accept(entry, stream, length)
        finally:
            self.lock.release()

    def _accept(self, entry, stream, length):
        mount = self._mount()
        deadline = time.monotonic() + 120
        descriptor = read_header(stream, length, deadline)
        authorize_descriptor(entry, descriptor)
        account_allowed(self.service._store, entry)
        root = self.root
        # Do not import into a preexisting directory on the container layer.
        self._same_mount(mount)
        folder = root / descriptor['call_id']
        if os.path.lexists(folder):
            read_existing(folder, entry, descriptor, verify_files=False)
            receive_members(stream, descriptor, deadline)
            self._same_mount(mount)
            receipt = read_existing(folder, entry, descriptor)
            message = validate_recording(folder, descriptor)
        else:
            ensure_budget(root, total_bytes(descriptor))
            receipt = receipt_for(entry, descriptor)
            with tempfile.TemporaryDirectory(prefix='.reserve-push-', dir=root) as temp:
                staged = Path(temp) / descriptor['call_id']
                staged.mkdir(mode=0o700)
                with directory(staged) as fd:
                    self._same_mount(mount)
                    dev = os.fstat(fd).st_dev
                    if (os.major(dev), os.minor(dev)) != (mount.major, mount.minor):
                        raise OSError('archive staging device mismatch')
                    # Pin the directory for every member write; a remount
                    # cannot redirect subsequent member opens into another volume.
                    receive_members(stream, descriptor, deadline, fd)
                self._same_mount(mount)
                message = validate_recording(staged, descriptor)
                commit_receipt(staged, receipt)
                with self.service._store._lock:
                    authorize_publish(self.service, entry, message)
                    self._same_mount(mount)
                    install_noreplace(staged, folder)
                    fsync_directory(root)
        with self.service._store._lock:
            self._same_mount(mount)
            existing = authorize_publish(self.service, entry, message)
            if receipt['published']:
                if not existing:
                    raise ArchiveConflict('published inbox receipt missing')
                return True
            publish_once(self.service, entry, message)
            self._same_mount(mount)
            commit_receipt(folder, receipt_for(entry, descriptor, published=True))
        return False
