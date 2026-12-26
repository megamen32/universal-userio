"""Narrow HTTP and existing database bridge to the native archive intake."""
from dataclasses import replace
import json
import math
import os
from pathlib import Path
import threading
import time

from . import call_audio, agentcall_archive_ownership
from .adapters import inbox_message_from_envelope
from .agentcall_archive_ingress import archive_message
from .agentcall_archive_wire import authorize_descriptor, call_uuid, is_account, is_peer
from .agentcall_archive_bridge import NativeArchive, ArchiveConflict


def validate_recording(folder, descriptor):
    manifest = json.loads((folder / 'manifest.json').read_bytes())
    call_id = descriptor['call_id']
    envelope = archive_message({'call_id': call_id, 'manifest': manifest}, descriptor['account_ref'])
    if (envelope['peer_id'] != descriptor['peer_ref'] or not math.isfinite(envelope['received_at'])
            or not 0 < envelope['received_at'] <= time.time() + 300):
        raise ValueError('archive peer or timestamp mismatch')
    conv = {'id': 'archive-check', 'source': 'phone', 'account_ref': descriptor['account_ref'],
            'peer_id': descriptor['peer_ref']}
    if not call_audio.validate_completed_recording(conv, dict(envelope, conversation_id=conv['id']), root=folder.parent):
        raise ValueError('invalid completed archive audio')
    return replace(inbox_message_from_envelope(envelope, received_at=time.time()), reconciliation=True)



def prepare_frame(call_id, account_ref, peer_ref, *, root=None):
    call_uuid(call_id)
    if not is_account(account_ref) or not is_peer(peer_ref):
        raise ValueError('explicit archive account/peer required')
    root = Path(root if root is not None else call_audio.ARCHIVE)
    proc = NativeArchive('prepare')
    try:
        proc.send_json(dict(root=str(root), call_id=call_id, account_ref=account_ref, peer_ref=peer_ref))
        ready = proc.expect('ready')
        validate_recording(root / call_id, ready['descriptor'])
    except BaseException:
        proc.close()
        raise
    return ready['descriptor'], ready['length'], proc.frame(ready['length'])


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



class ArchivePushReceiver:
    def __init__(self, service, root=None):
        self.service = service
        self.root = Path(root if root is not None else call_audio.ARCHIVE)
        self.lock = threading.Lock()
        self.mountpoint = os.environ.get('USERIO_ARCHIVE_PUSH_MOUNT', '')

    def _config(self, entry, length):
        scope = {k: entry[k] for k in ('user_id', 'account_ref', 'scope', 'source_node', 'peer_refs')}
        return dict(root=str(self.root), mountpoint=self.mountpoint, scope=scope, length=length)

    def accept(self, entry, stream, length):
        if not self.lock.acquire(blocking=False):
            raise OSError('archive receiver busy')
        try:
            account_allowed(self.service._store, entry)
            with NativeArchive('receive') as proc:
                proc.send_json(self._config(entry, length))
                proc.expect('configured')
                proc.relay(stream, length)
                ready = proc.expect('ready')
                descriptor = ready['descriptor']
                authorize_descriptor(entry, descriptor)
                folder = Path(ready['directory'])
                call_uuid(descriptor['call_id'])
                if (folder.name != descriptor['call_id'] or
                        (ready['staged'] and (folder.parent.parent != self.root or
                         not folder.parent.name.startswith('.reserve-push-'))) or
                        (not ready['staged'] and folder.parent != self.root)):
                    raise OSError('invalid native archive path')
                message = validate_recording(folder, descriptor)
                with self.service._store._lock:
                    existing = authorize_publish(self.service, entry, message)
                    if ready['published'] and not existing:
                        raise ArchiveConflict('published inbox receipt missing')
                    agentcall_archive_ownership.claim(self.service._store, entry, descriptor)
                    proc.command('commit', 'committed')
                    if not ready['published']:
                        publish_once(self.service, entry, message)
                    proc.command('publish', 'published')
                return ready['published']
        finally:
            self.lock.release()
