"""Import completed reserve-node call archives without duplicate inbox events.

Uses the operator's existing archive source and phone ingress credential. No
call, speech inference or device action is performed. Phone archives keep the
legacy source receipt and stable inbox event; other archives are copied only,
for their independently owned native call events.
"""
from __future__ import annotations

from contextlib import contextmanager
from datetime import datetime
import hashlib
import json
import logging
import os
from pathlib import Path
import re
import shutil
import signal
import stat
import subprocess
import tarfile
import tempfile
import time
import uuid

from .agentcall_ingress import UserIOIngressClient, userio_url_from_environment
from .call_audio import ARCHIVE, recording, validate_completed_recording

LOG = logging.getLogger(__name__)
FILES = {'manifest.json', 'caller.wav', 'assistant.wav', 'transcript.json',
         'transcript.txt', 'timeline.md', 'transcription-job.json'}
MAX_CALL_BYTES = 512 * 1024 * 1024
MAX_METADATA_BYTES = 2 * 1024 * 1024


def deferred_reason(error):
    """Return a closed diagnostic code without exposing exception data."""
    if isinstance(error, TimeoutError):
        return 'transfer_timeout'
    if isinstance(error, ConnectionError):
        return 'connection_failed'
    if isinstance(error, subprocess.SubprocessError):
        return 'subprocess_failed'
    if isinstance(error, tarfile.TarError):
        return 'archive_invalid'
    if isinstance(error, OSError):
        return 'io_failed'
    return 'validation_rejected'

# Sent on stdin to the existing remote Python, never installed or daemonized.
REMOTE = r'''
import hashlib, json, os, pathlib, stat, sys, tarfile, uuid
ROOT = pathlib.Path(REQUEST['root']).resolve()
FILES = ('manifest.json','caller.wav','assistant.wav','transcript.json',
         'transcript.txt','timeline.md','transcription-job.json')
def metadata(call_id):
    folder = ROOT / call_id
    if folder.is_symlink(): raise ValueError('linked archive')
    stats = {}
    for name in FILES:
        p = folder / name
        s = p.lstat()
        if not stat.S_ISREG(s.st_mode): raise ValueError('not a regular file')
        limit = 256*1024*1024 if name.endswith('.wav') else 131072
        if s.st_size > limit: raise ValueError('archive file exceeds limit')
        stats[name] = [s.st_size,s.st_mtime_ns]
    manifest = json.loads((folder/'manifest.json').read_text())
    job = json.loads((folder/'transcription-job.json').read_text())
    transcript = json.loads((folder/'transcript.json').read_text())
    if not all(isinstance(value, dict) for value in (manifest, job, transcript)):
        raise ValueError('invalid archive metadata')
    if (manifest.get('callId') != call_id or manifest.get('complete') is not True
        or job.get('callId') != call_id or job.get('status') != 'COMPLETE'
        or transcript.get('callId') != call_id
        or not isinstance(transcript.get('tracks'),dict)):
        return None
    fingerprint = hashlib.sha256(json.dumps(stats,sort_keys=True).encode()).hexdigest()
    return dict(call_id=call_id, recording_host=manifest.get('recordingHost'), fingerprint=fingerprint, bytes=sum(x[0] for x in stats.values()),
                manifest=manifest, manifest_sha256=hashlib.sha256((folder/'manifest.json').read_bytes()).hexdigest(),
                transcript_sha256=hashlib.sha256((folder/'transcript.json').read_bytes()).hexdigest())
if REQUEST['operation'] == 'list':
    result = []
    with os.scandir(ROOT) as entries:
        for i, entry in enumerate(entries):
            if i >= 4096: raise ValueError('source archive directory budget exceeded')
            if not entry.is_dir(follow_symlinks=False): continue
            try:
                call_id = str(uuid.UUID(entry.name))
                if call_id != entry.name: continue
                item = metadata(call_id)
                if item: result.append(item)
            except (OSError, ValueError, KeyError): continue
    raw = json.dumps(result).encode()
    if len(raw) > 2*1024*1024: raise ValueError('source metadata budget exceeded')
    sys.stdout.buffer.write(raw)
elif REQUEST['operation'] == 'export':
    call_id = str(uuid.UUID(REQUEST['call_id']))
    item = metadata(call_id)
    if not item or item['fingerprint'] != REQUEST['fingerprint']: raise ValueError('archive changed')
    with tarfile.open(fileobj=sys.stdout.buffer,mode='w|') as tar:
        for name in FILES:
            path = ROOT/call_id/name
            with path.open('rb') as stream:
                size = os.fstat(stream.fileno()).st_size
                info = tarfile.TarInfo(name); info.size = size; info.mode = 0o600
                tar.addfile(info,stream)
else: raise ValueError('unsupported archive operation')
'''


def save_json(path, data):
    path.parent.mkdir(parents=True, exist_ok=True, mode=0o700)
    temporary = path.with_suffix('.pending')
    with temporary.open('w') as stream:
        os.chmod(temporary, 0o600)
        json.dump(data, stream, ensure_ascii=False, sort_keys=True)
        stream.flush(); os.fsync(stream.fileno())
    os.replace(temporary, path)


@contextmanager
def deadline(seconds):
    def expired(*_): raise TimeoutError('archive transfer deadline exceeded')
    prior = signal.signal(signal.SIGALRM, expired)
    signal.alarm(seconds)
    try: yield
    finally:
        signal.alarm(0); signal.signal(signal.SIGALRM, prior)


# REMOVE_AFTER 2027-01-31: replace the Python SSH/tar source transport with the Rust archive intake source adapter;
# preserve read-only mount/SSH trust, immutable source files, exact account and per-file budgets.
class SSHArchives:
    def __init__(self, host, *, user='roomhacker', root='/var/lib/agentcall/recordings'):
        if not re.fullmatch(r'[a-zA-Z0-9.-]+', host) or not re.fullmatch(r'[a-zA-Z0-9_-]+', user):
            raise ValueError('configured SSH host/user required')
        root = str(root)
        if not os.path.isabs(root) or os.path.normpath(root) != root:
            raise ValueError('configured archive directory must be absolute and normalized')
        self.command = ['ssh', '-o', 'BatchMode=yes', '-o', 'StrictHostKeyChecking=yes',
                        '-o', 'ConnectTimeout=5', '-o', 'ServerAliveInterval=10',
                        '-o', 'ServerAliveCountMax=1', '-o', 'ControlPath=none',
                        '-o', 'ClearAllForwardings=yes', user+'@'+host, 'sudo -n python3 -']
        if os.getuid() == 0:
            self.command = ['runuser', '-u', user, '--'] + self.command
        self.root = root

    def script(self, request):
        request = dict(request, root=self.root)
        return ('REQUEST = '+repr(request)+'\n'+REMOTE).encode()

    def list(self):
        with deadline(25):
            with subprocess.Popen(self.command, stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                                  stderr=subprocess.DEVNULL) as process:
                try:
                    process.stdin.write(self.script({'operation':'list'})); process.stdin.close()
                    raw = process.stdout.read(MAX_METADATA_BYTES + 1)
                    if len(raw) > MAX_METADATA_BYTES: raise ValueError('source metadata exceeded limit')
                    if process.wait(timeout=5): raise ConnectionError('source archive read failed')
                finally:
                    if process.poll() is None: process.kill(); process.wait()
        result = json.loads(raw)
        if not isinstance(result, list): raise ValueError('source archive list required')
        return result

    def copy(self, item, destination):
        request = {'operation':'export', 'call_id':item['call_id'], 'fingerprint':item['fingerprint']}
        with deadline(120):
            with subprocess.Popen(self.command, stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                                  stderr=subprocess.DEVNULL) as process:
                try:
                    process.stdin.write(self.script(request)); process.stdin.close()
                    receive_tar(process.stdout, destination)
                    if process.wait(timeout=5): raise ConnectionError('source archive export failed')
                finally:
                    if process.poll() is None: process.kill(); process.wait()


# REMOVE_AFTER 2027-01-31: retire the Python local archive scanner/copy implementation after native read-only intake parity;
# retain source identity, malformed-call isolation, stat/hash change handling and bounded scanning.
class LocalArchives:
    """Read completed archives from a mounted, read-only local directory."""
    def __init__(self, root):
        self.root = Path(root).expanduser().resolve()

    def _folder(self, call_id):
        folder = (self.root / str(uuid.UUID(call_id))).resolve()
        if folder.parent != self.root or folder.is_symlink():
            raise ValueError('archive path outside configured source')
        return folder

    def _metadata(self, call_id):
        folder = self._folder(call_id)
        if not folder.is_dir():
            return None
        stats = {}
        for name in FILES:
            path = folder / name
            if path.is_symlink() or path.resolve().parent != folder:
                raise ValueError('archive path outside configured source')
            info = path.stat()
            if not stat.S_ISREG(info.st_mode):
                raise ValueError('not a regular file')
            limit = 256 * 1024 * 1024 if name.endswith('.wav') else 131072
            if info.st_size > limit:
                raise ValueError('archive file exceeds limit')
            stats[name] = [info.st_size, info.st_mtime_ns]
        manifest = json.loads((folder / 'manifest.json').read_text())
        job = json.loads((folder / 'transcription-job.json').read_text())
        transcript = json.loads((folder / 'transcript.json').read_text())
        if not all(isinstance(value, dict) for value in (manifest, job, transcript)):
            raise ValueError('invalid archive metadata')
        if (manifest.get('callId') != call_id or manifest.get('complete') is not True
                or job.get('callId') != call_id or job.get('status') != 'COMPLETE'
                or transcript.get('callId') != call_id
                or not isinstance(transcript.get('tracks'), dict)):
            return None
        return dict(call_id=call_id, recording_host=manifest.get('recordingHost'),
                    fingerprint=hashlib.sha256(json.dumps(stats, sort_keys=True).encode()).hexdigest(),
                    bytes=sum(item[0] for item in stats.values()), manifest=manifest,
                    manifest_sha256=hashlib.sha256((folder / 'manifest.json').read_bytes()).hexdigest(),
                    transcript_sha256=hashlib.sha256((folder / 'transcript.json').read_bytes()).hexdigest())

    def list(self):
        if not self.root.is_dir():
            raise OSError('configured archive source directory unavailable')
        result = []
        self.issues = []
        for index, entry in enumerate(self.root.iterdir()):
            if index >= 4096:
                raise ValueError('source archive directory budget exceeded')
            if entry.is_symlink() or not entry.is_dir():
                continue
            try:
                call_id = str(uuid.UUID(entry.name))
            except ValueError:
                continue
            if call_id != entry.name:
                continue
            try:
                item = self._metadata(call_id)
                if item:
                    result.append(item)
            except FileNotFoundError:
                # The producer may still be writing the required files.
                continue
            except (OSError, ValueError, KeyError, TypeError, RecursionError) as error:
                self.issues.append((call_id, error))
        return result

    def copy(self, item, destination):
        folder = self._folder(item['call_id'])
        current = self._metadata(item['call_id'])
        if not current or current['fingerprint'] != item['fingerprint']:
            raise ValueError('archive changed')
        for name in FILES:
            source = folder / name
            target = destination / name
            with source.open('rb') as stream, target.open('xb') as output:
                shutil.copyfileobj(stream, output, length=65536)
                output.flush(); os.fsync(output.fileno())

def receive_tar(stream, destination):
    seen, total = set(), 0
    with tarfile.open(fileobj=stream, mode='r|') as tar:
        for member in tar:
            if (member.name not in FILES or member.name in seen or not member.isreg()
                or member.size < 0 or member.size > (256*1024*1024 if member.name.endswith('.wav') else 131072)):
                raise ValueError('invalid archive member')
            seen.add(member.name); total += member.size
            if total > MAX_CALL_BYTES: raise ValueError('call archive exceeds byte budget')
            with (destination/member.name).open('xb') as output:
                os.chmod(output.name, 0o600)
                with tar.extractfile(member) as source:
                    shutil.copyfileobj(source, output, length=65536)
                output.flush(); os.fsync(output.fileno())
    if seen != FILES: raise ValueError('incomplete call archive transfer')


def archive_message(item, account_ref):
    manifest = item['manifest']; call_id = str(uuid.UUID(item['call_id']))
    peer = manifest.get('peerFields', {})
    if (manifest.get('callId') != call_id or manifest.get('complete') is not True
        or peer.get('accountRef') != account_ref
        or not re.fullmatch(r'phone:v1:[0-9a-f]{64}', str(peer.get('peerRef','')))):
        raise ValueError('archive does not belong to configured phone account/peer')
    at = datetime.fromisoformat(manifest['finishedAt'])
    if at.tzinfo is None: raise ValueError('archive timestamp needs timezone')
    return {'schema':'universal.inbox.message.v1', 'source':'phone',
            'message_id':'agentcall-archive-'+call_id, 'sender':call_id,
            'sender_name':'ИИ-помощник', 'body':'Звонок завершён', 'direction':'system',
            'peer_id':peer['peerRef'], 'conversation_title':str(peer.get('peerLabel',''))[:200],
            'received_at':at.timestamp()}


class ArchiveDiskBudget(OSError):
    """The configured global disk reserve/budget ends this round."""


class ArchiveCheckpointError(OSError):
    """A durable state write failed; do not proceed with uncertain receipts."""


class InvalidArchiveContent(ValueError):
    """An unchanged, structurally invalid source does not need another copy."""


def archive_reason(error):
    # Avoid logging file paths, peer identities, transcript text, or remote
    # diagnostics. These reasons are fixed by the importer, not the archive.
    known = {
        'invalid archive metadata', 'invalid archive identity', 'invalid archive peer fields',
        'archive does not belong to configured phone account/peer', 'archive timestamp needs timezone',
        'archive changed', 'archive changed during transfer', 'existing call archive collision; preserve both sources',
        'source recording is invalid', 'imported recording is invalid', 'archive checkpoint budget exceeded',
        'archive path outside configured source', 'not a regular file', 'archive file exceeds limit',
        'invalid archive member', 'incomplete call archive transfer', 'call archive exceeds byte budget',
    }
    value = str(error)
    return value if value in known else type(error).__name__


def source_signature(item):
    # The existing fingerprint describes sizes/mtimes. Manifest/transcript
    # bytes have SHA256 receipts; WAVs receive bounded structural/size checks,
    # not a cryptographic digest of valid PCM with unchanged metadata.
    return [item['fingerprint'], item['manifest_sha256'], item['transcript_sha256']]


def archive_identity(item, call_id):
    manifest = item.get('manifest')
    if not isinstance(manifest, dict):
        raise ValueError('invalid archive metadata')
    peer = manifest.get('peerFields', {})
    if not isinstance(peer, dict):
        raise ValueError('invalid archive peer fields')
    account, address = peer.get('accountRef'), peer.get('peerRef')
    if account is None or account == '':
        return None  # Old unbound test calls are not inbox archives.
    if (manifest.get('callId') != call_id or manifest.get('complete') is not True
            or any(not isinstance(value, str) or not 0 < len(value) <= 512
                   or value != value.strip() or any(ord(char) < 32 or ord(char) == 127 for char in value)
                   for value in (account, address))):
        raise ValueError('invalid archive identity')
    if (type(item.get('bytes')) is not int or not 0 < item['bytes'] <= MAX_CALL_BYTES
            or any(not isinstance(value, str) or re.fullmatch(r'[0-9a-f]{64}', value) is None
                   for value in source_signature(item))):
        raise ValueError('invalid archive metadata')
    return account, address


def structural_check(root, call_id, account, address, phone, message=None):
    # This is an internal structural check, never an inbox event or an
    # ownership grant. The native source at readback is the actual conversation
    # (not inferred from a manifest label or account-name convention).
    source = 'phone' if phone else 'telegram'
    conv = dict(source=source, id='archive-check', account_ref=account, peer_id=address)
    probe = dict(message or {'source': source, 'sender': call_id,
                             'message_id': 'archive-check-' + call_id}, conversation_id=conv['id'])
    try:
        return validate_completed_recording(conv, probe, root=root)
    except (EOFError, TypeError):
        return False


class ArchiveIngress:
    def __init__(self, source, publisher, *, archive=ARCHIVE,
                 state=Path('/var/lib/universal-userio/agentcall-reserve44.json'),
                 account_ref='phone100', disk_budget=5*1024**3,
                 recording_host='server-44', min_free_bytes=20*1024**3):
        self.source, self.publisher = source, publisher
        self.archive, self.state = Path(archive), Path(state)
        self.account_ref, self.disk_budget = account_ref, disk_budget
        self.min_free_bytes = min_free_bytes
        if not re.fullmatch(r'[a-zA-Z0-9.-]+', recording_host):
            raise ValueError('configured recording host required')
        self.recording_host = recording_host

    def _checkpoint(self, state):
        try:
            save_json(self.state, state)
        except OSError as error:
            raise ArchiveCheckpointError('archive checkpoint write failed') from error

    def _skip_bad(self, state, call_id, error, item=None):
        reason = archive_reason(error)
        errors = state.setdefault('errors', {})
        if call_id not in errors and len(errors) >= 10000:
            return  # Keep the error checkpoint bounded just like the calls map.
        prior = errors.setdefault(call_id, {'reasons': []})
        changed = False
        if reason not in prior['reasons']:
            LOG.warning('Call archive %s skipped: %s', call_id, reason)
            prior['reasons'].append(reason)
            changed = True
        if isinstance(error, InvalidArchiveContent) and item is not None:
            signature = source_signature(item)
            if prior.get('invalid_source') != signature:
                prior['invalid_source'] = signature
                changed = True
        if changed:
            self._checkpoint(state)

    def _copy_archive(self, item, folder, call_id, account, address, phone, message, calls):
        if (sum(c.get('bytes', 0) for c in calls.values()) + item['bytes'] > self.disk_budget
                or shutil.disk_usage(self.archive).free < self.min_free_bytes + item['bytes']):
            raise ArchiveDiskBudget('archive disk reserve/budget unavailable')
        temporary = Path(tempfile.mkdtemp(prefix='.reserve44-', dir=self.archive))
        try:
            staged = temporary / call_id
            staged.mkdir(mode=0o700)
            self.source.copy(item, staged)
            for name, key in [('manifest.json', 'manifest_sha256'), ('transcript.json', 'transcript_sha256')]:
                if hashlib.sha256((staged / name).read_bytes()).hexdigest() != item[key]:
                    raise ValueError('archive changed during transfer')
            if not structural_check(temporary, call_id, account, address, phone, message):
                raise InvalidArchiveContent('source recording is invalid')
            if sum((staged / name).stat().st_size for name in FILES) != item['bytes']:
                raise ValueError('archive changed during transfer')
            if phone:
                save_json(staged / 'reserve-source.json', {
                    'host': self.recording_host, 'fingerprint': item['fingerprint']})
            if folder.exists() or folder.is_symlink():
                raise ValueError('existing call archive collision; preserve both sources')
            os.rename(staged, folder)
        finally:
            if temporary.exists():
                shutil.rmtree(temporary)

    # REMOVE_AFTER 2027-01-31: retire the Python transfer/checkpoint effect loop after Rust intake supports both phone and native receipts;
    # retain the existing account authorization, stable inbox projection and recovery semantics.
    def _import_one(self, item, state, call_id):
        source_host = item.get('recording_host')
        if source_host is not None and source_host != self.recording_host:
            return 0
        identity = archive_identity(item, call_id)
        if identity is None:
            return 0
        account, address = identity
        phone = account == self.account_ref
        if not phone and address.startswith('phone:v1:'):
            raise ValueError('archive does not belong to configured phone account/peer')
        message = archive_message(item, self.account_ref) if phone else None
        calls = state['calls']
        previous = calls.get(call_id, {})
        signature = source_signature(item)
        same = previous.get('fingerprint') == item['fingerprint'] and (
            'source_signature' not in previous or previous['source_signature'] == signature)
        if phone and same and previous.get('published'):
            return 0
        if not phone and same and previous.get('kind') == 'native' and previous.get('done'):
            return 0
        if state.get('errors', {}).get(call_id, {}).get('invalid_source') == signature:
            # Statically unchanged corrupt content should not be copied every
            # round. A mounted source can be checked cheaply by its WAV
            # headers/metadata again, so a repaired file with restored mtimes
            # is not stuck forever. No full WAV reads or rehashing of history.
            if (not isinstance(self.source, LocalArchives) or
                    not structural_check(self.source.root, call_id, account, address, phone, message)):
                return 0
        if len(calls) >= 10000 and call_id not in calls:
            raise ValueError('archive checkpoint budget exceeded')

        folder = self.archive / call_id
        if folder.is_symlink():
            raise ValueError('existing call archive collision; preserve both sources')
        if not folder.exists():
            self._copy_archive(item, folder, call_id, account, address, phone, message, calls)

        receipt = folder / 'reserve-source.json'
        if phone:
            if (receipt.is_symlink() or not receipt.is_file()
                    or json.loads(receipt.read_text()).get('fingerprint') != item['fingerprint']):
                raise ValueError('existing call archive collision; preserve both sources')
            conv = {'source': 'phone', 'id': 'archive-check',
                    'account_ref': self.account_ref, 'peer_id': message['peer_id']}
            audio = recording(conv, dict(message, conversation_id=conv['id']), root=self.archive)
            if not audio or not audio['complete']:
                raise ValueError('imported recording is invalid')
        else:
            # Old native archives are already addressed by their call event.
            # Do not overwrite or graft a phone receipt onto an existing UUID.
            if (receipt.exists() or receipt.is_symlink()
                    or not structural_check(self.archive, call_id, account, address, phone)):
                raise ValueError('existing call archive collision; preserve both sources')

        calls[call_id] = {'fingerprint': item['fingerprint'], 'source_signature': signature,
                          'bytes': item['bytes'], 'kind': 'phone' if phone else 'native',
                          'published': False, 'done': not phone}
        self._checkpoint(state)
        if phone:
            self.publisher.publish(message)
            calls[call_id].update(published=True, done=True)
            self._checkpoint(state)
        return 1

    def sync_once(self):
        state = json.loads(self.state.read_text()) if self.state.exists() else {'calls': {}}
        imported = 0
        self.archive.mkdir(parents=True, exist_ok=True, mode=0o700)
        items = self.source.list()
        for call_id, error in getattr(self.source, 'issues', ()):
            self._skip_bad(state, call_id, error)
        for item in items:
            try:
                call_id = str(uuid.UUID(item['call_id']))
            except (ValueError, KeyError, TypeError, AttributeError):
                # No canonical call identity to attach a durable reason to.
                continue
            if call_id != item['call_id']:
                continue
            try:
                imported += self._import_one(item, state, call_id)
            except (ArchiveDiskBudget, ArchiveCheckpointError):
                raise
            except (OSError, ValueError, KeyError, TypeError, AttributeError, EOFError,
                    RuntimeError, OverflowError, subprocess.SubprocessError, tarfile.TarError) as error:
                self._skip_bad(state, call_id, error, item)
        return imported


def main():
    logging.basicConfig(level=logging.INFO)
    token = os.environ.get('USERIO_BEARER_TOKEN') or os.environ.get('USERIO_API_TOKEN')
    if not token: raise SystemExit('existing UserIO ingress credential required')
    account = os.environ.get('USERIO_ACCOUNT_ID','phone100')
    recording_host = os.environ.get('USERIO_ARCHIVE_RECORDING_HOST', 'server-44')
    local_root = os.environ.get('USERIO_ARCHIVE_LOCAL_DIR')
    if local_root:
        source = LocalArchives(local_root)
    else:
        source = SSHArchives(os.environ.get('USERIO_ARCHIVE_SSH_HOST', 'server-44'),
                             root=os.environ.get('USERIO_ARCHIVE_SOURCE_DIR', str(ARCHIVE)))
    ingress = ArchiveIngress(source,
        UserIOIngressClient(userio_url_from_environment(), token, account_id=account),
        account_ref=account, recording_host=recording_host)
    while True:
        try:
            count = ingress.sync_once()
            if count: LOG.info('Completed call archives processed: %s', count)
        except (OSError, ValueError, KeyError, subprocess.SubprocessError, tarfile.TarError) as error:
            LOG.warning('Reserve archive sync deferred: reason=%s', deferred_reason(error))
        time.sleep(15)


if __name__ == '__main__': main()
