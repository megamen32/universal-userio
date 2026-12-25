"""Bounded, fixed-member reserve archive frame; no tar paths or compression.

A four-byte network-order header length, canonical JSON descriptor, then
exactly seven file bodies in sorted name order. The descriptor fingerprints
all file lengths and SHA256 digests. There are no URL/path fields.
"""
from contextlib import contextmanager
import hashlib
import json
import os
import re
import stat
import struct
import time
import uuid

from .agentcall_archive_ingress import FILES, MAX_CALL_BYTES

CONTENT_TYPE = 'application/vnd.userio.phone-archive.v1'
PATH = '/v1/internal/phone-archives'
SCOPE = 'phone-archive-v1'
NODE = 'server-44'
MAX_HEADER = 8192
MAX_BODY = 4 + MAX_HEADER + MAX_CALL_BYTES
FILE_NAMES = tuple(sorted(FILES))
DIGEST = re.compile(r'[0-9a-f]{64}')
PEER = re.compile(r'phone:v1:[0-9a-f]{64}')
ACCOUNT = re.compile(r'[A-Za-z0-9_.:-]{1,128}')
CHUNK = 65536


def canonical(value):
    return json.dumps(value, sort_keys=True, separators=(',', ':')).encode()


def unique_dict(pairs):
    result = {}
    for key, value in pairs:
        if key in result:
            raise ValueError('duplicate archive JSON key')
        result[key] = value
    return result


def decode(raw):
    return json.loads(raw, object_pairs_hook=unique_dict)


def is_peer(value):
    return isinstance(value, str) and PEER.fullmatch(value) is not None


def is_account(value):
    return isinstance(value, str) and ACCOUNT.fullmatch(value) is not None


def call_uuid(value):
    if not isinstance(value, str) or str(uuid.UUID(value)) != value:
        raise ValueError('canonical archive ID required')
    return value


def valid_registration(entry):
    """Opt-in scoped credential; the existing Telegram shape is not a grant."""
    return (isinstance(entry, dict)
            and set(entry) == {'user_id', 'account_ref', 'token_file', 'scope', 'source_node', 'peer_refs'}
            and all(isinstance(entry[k], str) and 0 < len(entry[k]) <= 4096
                    for k in ('user_id', 'token_file'))
            and entry['scope'] == SCOPE and entry['source_node'] == NODE
            and is_account(entry['account_ref']) and isinstance(entry['peer_refs'], list)
            and 0 < len(entry['peer_refs']) <= 4096
            and all(is_peer(p) for p in entry['peer_refs'])
            and len(set(entry['peer_refs'])) == len(entry['peer_refs']))


def limit_for(name):
    return 256 * 1024 * 1024 if name.endswith('.wav') else 131072


def with_fingerprint(value):
    return {**value, 'fingerprint': hashlib.sha256(canonical(value)).hexdigest()}


def validate_descriptor(value):
    if (not isinstance(value, dict)
            or set(value) != {'version', 'source_node', 'call_id', 'account_ref', 'peer_ref', 'files', 'fingerprint'}
            or type(value['version']) is not int or value['version'] != 1
            or not isinstance(value['source_node'], str)
            or not is_account(value['account_ref']) or not is_peer(value['peer_ref'])
            or not isinstance(value['files'], dict) or set(value['files']) != FILES):
        raise ValueError('invalid archive descriptor')
    call_uuid(value['call_id'])
    for name, meta in value['files'].items():
        if (not isinstance(meta, dict) or set(meta) != {'bytes', 'sha256'}
                or type(meta['bytes']) is not int or not 0 <= meta['bytes'] <= limit_for(name)
                or not isinstance(meta['sha256'], str) or DIGEST.fullmatch(meta['sha256']) is None):
            raise ValueError('invalid member descriptor')
    if total_bytes(value) > MAX_CALL_BYTES or with_fingerprint({k: v for k, v in value.items()
            if k != 'fingerprint'})['fingerprint'] != value['fingerprint']:
        raise ValueError('archive fingerprint or byte limit invalid')
    return value


def total_bytes(value):
    return sum(meta['bytes'] for meta in value['files'].values())


def authorize_descriptor(entry, value):
    if (not valid_registration(entry) or value['source_node'] != entry['source_node']
            or value['account_ref'] != entry['account_ref'] or value['peer_ref'] not in entry['peer_refs']):
        raise PermissionError('archive scope denied')


def read_chunks(stream, length, deadline):
    """Bound each read and total duration; caller sets socket idle timeout."""
    remaining = length
    read = getattr(stream, 'read1', stream.read)
    while remaining:
        if time.monotonic() >= deadline:
            raise TimeoutError('archive transfer deadline')
        chunk = read(min(CHUNK, remaining))
        if not chunk or len(chunk) > remaining:
            raise ValueError('incomplete archive frame')
        remaining -= len(chunk)
        yield chunk


def read_header(stream, length, deadline):
    if type(length) is not int or not 4 < length <= MAX_BODY:
        raise ValueError('archive request length invalid')
    count, = struct.unpack('!I', b''.join(read_chunks(stream, 4, deadline)))
    if not 0 < count <= MAX_HEADER or 4 + count > length:
        raise ValueError('archive descriptor length invalid')
    raw = b''.join(read_chunks(stream, count, deadline))
    value = validate_descriptor(decode(raw))
    if canonical(value) != raw or 4 + count + total_bytes(value) != length:
        raise ValueError('archive length or canonical descriptor invalid')
    return value


def receive_members(stream, descriptor, deadline, destination_fd=None):
    """Verify every byte even on retry; no new files when destination_fd is None."""
    for name in FILE_NAMES:
        meta = descriptor['files'][name]
        digest = hashlib.sha256()
        output = None
        try:
            if destination_fd is not None:
                fd = os.open(name, os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600, dir_fd=destination_fd)
                output = os.fdopen(fd, 'wb')
            for chunk in read_chunks(stream, meta['bytes'], deadline):
                digest.update(chunk)
                if output is not None:
                    output.write(chunk)
            if digest.hexdigest() != meta['sha256']:
                raise ValueError('archive member hash mismatch')
            if output is not None:
                output.flush()
                os.fsync(output.fileno())
        finally:
            if output is not None:
                output.close()


@contextmanager
def directory(path):
    fd = os.open(path, os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW)
    try:
        yield fd
    finally:
        os.close(fd)


@contextmanager
def regular_file(dir_fd, name, limit):
    fd = os.open(name, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK, dir_fd=dir_fd)
    with os.fdopen(fd, 'rb') as stream:
        metadata = os.fstat(stream.fileno())
        if not stat.S_ISREG(metadata.st_mode) or not 0 <= metadata.st_size <= limit:
            raise ValueError('invalid regular archive file')
        yield stream, metadata.st_size


def inspect_members(folder):
    result = {}
    with directory(folder) as fd:
        for name in FILE_NAMES:
            with regular_file(fd, name, limit_for(name)) as (stream, length):
                digest = hashlib.sha256()
                remaining = length
                while remaining:
                    chunk = stream.read(min(CHUNK, remaining))
                    if not chunk:
                        raise ValueError('archive member changed')
                    remaining -= len(chunk)
                    digest.update(chunk)
                if stream.read(1):
                    raise ValueError('archive member changed')
                result[name] = {'bytes': length, 'sha256': digest.hexdigest()}
    return result


def read_json(folder, name, limit=131072):
    with directory(folder) as fd, regular_file(fd, name, limit) as (stream, length):
        raw = stream.read(limit + 1)
        if len(raw) != length:
            raise ValueError('archive JSON changed')
        return decode(raw)


def make_frame(folder, descriptor):
    """Producer-side bounded iterator for a validated local archive only.

    The caller must use the separately authorized transport and exact content
    length. No URL or credential is accepted, and no network I/O occurs here.
    """
    descriptor = validate_descriptor(descriptor)
    raw = canonical(descriptor)
    if len(raw) > MAX_HEADER:
        raise ValueError('archive descriptor exceeds limit')
    yield struct.pack('!I', len(raw)) + raw
    with directory(folder) as fd:
        for name in FILE_NAMES:
            meta = descriptor['files'][name]
            with regular_file(fd, name, limit_for(name)) as (stream, length):
                if length != meta['bytes']:
                    raise ValueError('archive changed before transfer')
                digest = hashlib.sha256()
                remaining = length
                while remaining:
                    chunk = stream.read(min(CHUNK, remaining))
                    if not chunk:
                        raise ValueError('archive changed during transfer')
                    remaining -= len(chunk)
                    digest.update(chunk)
                    yield chunk
                if stream.read(1) or digest.hexdigest() != meta['sha256']:
                    raise ValueError('archive changed during transfer')
