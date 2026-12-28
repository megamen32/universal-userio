"""Narrow compatibility adapters for the existing phone lease and call jobs.

The phone lease is still issued by its real native systemd unit and unchanged
host guard. This module never grants a lease itself. Transcription runs in the
voice container, once per explicit submission, within its aggregate budget.
"""
from __future__ import annotations

import fcntl
import json
import logging
import os
from pathlib import Path
import re
import signal
import shutil
import subprocess
import sys
import time

STATE = Path('/var/lib/universal-userio/container-platform')
RECORDINGS = Path('/var/lib/agentcall/recordings')
JOBS = RECORDINGS / '.container-jobs'
UNIT = 'agentcall-gatewayd.service'
HELPER = '/usr/local/lib/userio-container-platform.py'
_HANDOVER_WARNINGS = {}

def _warn_once(key, reason, message, *, exc_info=False):
    if _HANDOVER_WARNINGS.get(key) == reason:
        return
    _HANDOVER_WARNINGS[key] = reason
    LOG.warning(message, exc_info=exc_info)

def next_scan_at(now, did_work):
    return now + (1 if did_work else 60)


HANDOVER_FILES = ('manifest.json', 'caller.wav', 'assistant.wav', 'transcript.json',
                  'transcript.txt', 'timeline.md', 'transcription-job.json')
HANDOVER_MIN_FREE = 20 * 1024 ** 3
HANDOVER_RETENTION = 7 * 24 * 60 * 60
LOG = logging.getLogger(__name__)


def private_write(path, value):
    temporary = path.with_suffix('.tmp')
    with temporary.open('w') as stream:
        os.chmod(temporary, 0o600)
        json.dump(value, stream)
    temporary.replace(path)


def lease_arguments(args):
    if not args or len(args) > 16 or any(len(v) > 256 for v in args):
        raise ValueError('invalid lease request')
    if args[0] == 'acquire':
        # Match the existing gateway's fixed system requests; never an agent
        # impersonating a native invocation or an arbitrary host command.
        pairs = dict(zip(args[1::2], args[2::2]))
        if len(args) != 9 or set(pairs) != {'--actor-type', '--owner', '--purpose', '--minutes'}:
            raise ValueError('invalid lease acquisition')
        if pairs['--actor-type'] != 'system' or pairs['--owner'] not in {
                'system:agentcall-tts-google', 'system:agentcall-tts', 'system:agentcall-gatewayd'}:
            raise ValueError('unsupported lease owner')
        if pairs['--minutes'] != '3' or not pairs['--purpose'].strip():
            raise ValueError('invalid lease bounds')
    elif args[0] in {'check', 'release'}:
        if len(args) != 2 or not re.fullmatch('[0-9a-f]{32}', args[1]):
            raise ValueError('invalid lease ID')
    else:
        raise ValueError('unsupported lease operation')
    return args


def lease_proxy(args):
    lease_arguments(args)
    command = ['runuser', '-u', 'roomhacker', '--', 'ssh', '-o', 'BatchMode=yes',
               '-o', 'ConnectTimeout=3', 'roomhacker@127.0.0.1',
               'sudo -n python3 ' + HELPER + ' host-lease']
    result = subprocess.run(command, input=json.dumps(args).encode(), capture_output=True, timeout=9)
    sys.stdout.buffer.write(result.stdout)
    sys.stderr.buffer.write(result.stderr)
    return result.returncode


def host_lease():
    args = lease_arguments(json.loads(sys.stdin.buffer.read(4097)))
    STATE.mkdir(mode=0o700, parents=True, exist_ok=True)
    with (STATE / 'lease.lock').open('a') as lock:
        deadline = time.monotonic() + .5
        while True:
            try:
                fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
                break
            except BlockingIOError:
                if time.monotonic() >= deadline:
                    raise RuntimeError('phone lease adapter is busy') from None
                time.sleep(.05)
        private_write(STATE / 'request.json', {'args': args, 'created_at': time.time()})
        (STATE / 'response.json').unlink(missing_ok=True)
        subprocess.run(['systemctl', 'start', UNIT], check=True, timeout=8)
        result = json.loads((STATE / 'response.json').read_text())
    sys.stdout.write(result['stdout']); sys.stderr.write(result['stderr'])
    return result['returncode']


def native_lease():
    # Consume before the guard. An old deployment script restarting this unit
    # cannot replay the previous lease request, including an uncertain result.
    claimed = STATE / 'claimed.json'
    (STATE / 'request.json').replace(claimed)
    request = json.loads(claimed.read_text())
    if not 0 <= time.time() - request['created_at'] <= 10:
        raise ValueError('expired phone lease request')
    args = lease_arguments(request['args'])
    result = subprocess.run(['/usr/local/bin/s21-lease', *args], capture_output=True, text=True, timeout=6)
    private_write(STATE / 'response.json', dict(returncode=result.returncode,
                  stdout=result.stdout[:8192], stderr=result.stderr[:8192]))
    return 0  # A legitimate busy refusal is returned to the caller, not retried.


def submit(args):
    if len(args) != 3 or args[:2] != ['start', '--no-block']:
        raise ValueError('only call transcription submission is supported')
    match = re.fullmatch(r'agentcall-transcribe@([0-9a-f-]{36})\.service', args[2])
    if not match:
        raise ValueError('unsupported container system command')
    import uuid
    identity = str(uuid.UUID(match[1]))
    if identity != match[1] or not (RECORDINGS / identity / 'manifest.json').is_file():
        raise ValueError('existing call archive required')
    JOBS.mkdir(mode=0o700, exist_ok=True)
    if len(list(JOBS.iterdir())) >= 4096:
        raise RuntimeError('transcription queue capacity')
    try:
        fd = os.open(JOBS / (identity + '.json'), os.O_CREAT | os.O_EXCL | os.O_WRONLY, 0o600)
    except FileExistsError:
        return 0
    with os.fdopen(fd, 'w') as stream:
        json.dump(dict(id=identity, status='QUEUED', submitted_at=time.time()), stream)
        stream.flush(); os.fsync(stream.fileno())
    return 0



def _create_queue(queue, record):
    try:
        fd = os.open(queue, os.O_CREAT | os.O_EXCL | os.O_WRONLY, 0o600)
    except FileExistsError:
        return False
    with os.fdopen(fd, 'w') as stream:
        json.dump(record, stream)
        stream.flush(); os.fsync(stream.fileno())
    return True


def recover_transcription_jobs():
    JOBS.mkdir(mode=0o700, exist_ok=True)
    for folder in sorted(RECORDINGS.iterdir()):
        if not folder.is_dir() or folder.name == JOBS.name:
            continue
        manifest_path = folder / 'manifest.json'
        claim = folder / 'transcription-job.json'
        if not manifest_path.is_file() or not claim.is_file():
            continue
        try:
            manifest = json.loads(manifest_path.read_text())
            record = json.loads(claim.read_text())
        except (OSError, ValueError, TypeError):
            continue
        if manifest.get('complete') is not True:
            continue
        # Existing transcript evidence means active or terminal work; never
        # relaunch it from a stale claim.
        if (folder / 'transcript.json').is_file():
            continue
        if record.get('status') != 'SUBMIT_FAILED':
            continue
        try:
            attempts = int(record.get('submitAttempts', 1))
        except (TypeError, ValueError):
            continue
        if attempts < 1 or (record.get('status') == 'SUBMIT_FAILED' and attempts >= 3):
            continue
        queue = JOBS / f'{folder.name}.json'
        if _create_queue(queue, {'id': folder.name, 'status': 'QUEUED', 'submitted_at': time.time()}):
            return 1
    return 0



def next_scan_at(now, did_work):
    return now + (1 if did_work else 60)

def process_transcription_round(now, scan_at):
    did_work = False
    if now >= scan_at:
        handover_dir = os.environ.get('USERIO_CALL_HANDOVER_DIR')
        if handover_dir:
            try:
                uid = int(os.environ.get('USERIO_CALL_HANDOVER_UID', '1000'))
                gid = int(os.environ.get('USERIO_CALL_HANDOVER_GID', '1000'))
                did_work = bool(hand_over_finished(RECORDINGS, handover_dir, uid, gid))
            except Exception as error:
                _warn_once('round', type(error).__name__, 'call handover round failed', exc_info=True)
        did_work = bool(recover_transcription_jobs()) or did_work
        scan_at = next_scan_at(now, did_work)
    for path in sorted(JOBS.glob('*.json')):
        record = json.loads(path.read_text())
        if record['status'] != 'QUEUED':
            continue
        record['status'] = 'RUNNING'; private_write(path, record)
        try:
            result = subprocess.run([sys.executable,
                '/usr/local/lib/agentcall/agentcall_recording_transcribe.py',
                str(RECORDINGS / record['id'] / 'manifest.json')], timeout=1200)
            record['status'] = 'COMPLETE' if result.returncode == 0 else 'FAILED'
        except subprocess.TimeoutExpired:
            record['status'] = 'UNKNOWN'
        private_write(path, record)
        return now
    return scan_at


def _handover_uuid(name):
    import uuid
    try:
        value = str(uuid.UUID(name))
    except (ValueError, AttributeError):
        return None
    return value if value == name else None


def _handover_state(path):
    try:
        value = json.loads(path.read_text())
        return set(value.get('handed', [])) if isinstance(value, dict) else set()
    except (FileNotFoundError, OSError, ValueError, TypeError):
        return set()


def _handover_save_state(path, handed):
    value = {'handed': sorted(handed)}
    try:
        if json.loads(path.read_text()) == value:
            return False
    except (FileNotFoundError, OSError, ValueError, TypeError):
        pass
    private_write(path, value)
    return True


def _handover_remove_tree(path):
    if path.is_symlink():
        path.unlink()
    elif path.is_dir():
        shutil.rmtree(path)


def _handover_copy_file(source, target, uid, gid):
    if source.is_symlink() or not source.is_file() or source.resolve().parent != source.parent.resolve():
        raise ValueError('invalid source archive file')
    with source.open('rb') as src, target.open('xb') as dst:
        shutil.copyfileobj(src, dst, length=1024 * 1024)
        dst.flush()
        os.fchmod(dst.fileno(), 0o640)
        os.fsync(dst.fileno())
    os.chown(target, uid, gid)


def hand_over_finished(source, target, uid=1000, gid=1000):
    """Atomically hand one completed recording to a read-only UserIO folder."""
    source = Path(source).resolve()
    target = Path(target).resolve()
    if source == target:
        raise ValueError('handover source and target must differ')
    if not source.is_dir():
        raise OSError('handover source directory unavailable')
    target.mkdir(parents=True, exist_ok=True, mode=0o750)
    os.chmod(target, 0o750)
    os.chown(target, uid, gid)
    state_path = target / '.handed.json'
    handed = _handover_state(state_path)
    cutoff = time.time() - HANDOVER_RETENTION

    for entry in list(target.iterdir()):
        call_id = _handover_uuid(entry.name)
        if call_id and not entry.is_symlink() and entry.is_dir():
            try:
                if entry.stat().st_mtime < cutoff:
                    _handover_remove_tree(entry)
                    handed.add(call_id)
            except OSError:
                _warn_once(f'retention:{entry.name}', 'retention', f'call handover retention failed for {entry}', exc_info=True)
    _handover_save_state(state_path, handed)

    if shutil.disk_usage(target).free < HANDOVER_MIN_FREE:
        _warn_once('disk', 'low-free', 'call handover skipped: archive disk below 20 GB free')
        return 0

    for entry in sorted(source.iterdir(), key=lambda item: item.name):
        call_id = _handover_uuid(entry.name)
        if not call_id or entry.is_symlink() or not entry.is_dir() or call_id in handed:
            continue
        final = target / call_id
        if final.exists():
            if final.is_dir() and not final.is_symlink():
                handed.add(call_id)
                _handover_save_state(state_path, handed)
            continue
        temporary = target / ('.' + call_id + '.tmp')
        try:
            if temporary.exists() or temporary.is_symlink():
                _handover_remove_tree(temporary)
            manifest = json.loads((entry / 'manifest.json').read_text())
            job = json.loads((entry / 'transcription-job.json').read_text())
            if manifest.get('callId') != call_id or manifest.get('complete') is not True:
                continue
            if job.get('callId') != call_id or job.get('status') != 'COMPLETE':
                continue
            for name in HANDOVER_FILES:
                path = entry / name
                if path.is_symlink() or path.resolve().parent != entry.resolve():
                    raise ValueError('invalid source archive file')
            temporary.mkdir(mode=0o750)
            os.chown(temporary, uid, gid)
            for name in HANDOVER_FILES:
                _handover_copy_file(entry / name, temporary / name, uid, gid)
            os.chmod(temporary, 0o750)
            directory_fd = os.open(temporary, os.O_RDONLY)
            try:
                os.fsync(directory_fd)
            finally:
                os.close(directory_fd)
            os.replace(temporary, final)
            directory_fd = os.open(target, os.O_RDONLY)
            try:
                os.fsync(directory_fd)
            finally:
                os.close(directory_fd)
            handed.add(call_id)
            _handover_save_state(state_path, handed)
            return 1
        except Exception:
            _warn_once(f'call:{call_id}', 'invalid', f'call handover skipped {call_id}', exc_info=True)
            try:
                if temporary.exists() or temporary.is_symlink():
                    _handover_remove_tree(temporary)
            except OSError:
                _warn_once(f'cleanup:{temporary.name}', 'cleanup', f'call handover cleanup failed for {temporary}', exc_info=True)

    return 0


def transcriptions():
    JOBS.mkdir(mode=0o700, exist_ok=True)
    stopping = False
    def stop(*_):
        nonlocal stopping
        stopping = True
    signal.signal(signal.SIGTERM, stop)
    for path in JOBS.glob('*.json'):
        record = json.loads(path.read_text())
        if record['status'] == 'RUNNING':
            record['status'] = 'UNKNOWN'; private_write(path, record)
    scan_at = 0
    while not stopping:
        now = time.monotonic()
        scan_at = process_transcription_round(now, scan_at)
        time.sleep(max(0, scan_at - time.monotonic()))
    return 0


def main():
    modes = {'lease': lambda: lease_proxy(sys.argv[2:]), 'host-lease': host_lease,
             'native-lease': native_lease, 'submit': lambda: submit(sys.argv[2:]),
             'transcriptions': transcriptions}
    return modes[sys.argv[1]]()


if __name__ == '__main__':
    sys.exit(main())
