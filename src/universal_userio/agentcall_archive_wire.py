"""Bounded, fixed-member reserve archive frame; no tar paths or compression.

A four-byte network-order header length, canonical JSON descriptor, then
exactly seven file bodies in sorted name order. The descriptor fingerprints
all file lengths and SHA256 digests. There are no URL/path fields.
"""
import re
import uuid

from .agentcall_archive_ingress import MAX_CALL_BYTES

CONTENT_TYPE = 'application/vnd.userio.phone-archive.v1'
PATH = '/v1/internal/phone-archives'
SCOPE = 'phone-archive-v1'
NODE = 'server-44'
MAX_HEADER = 8192
MAX_BODY = 4 + MAX_HEADER + MAX_CALL_BYTES
PEER = re.compile(r'phone:v1:[0-9a-f]{64}')
ACCOUNT = re.compile(r'[A-Za-z0-9_.:-]{1,128}')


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


def authorize_descriptor(entry, value):
    if (not valid_registration(entry) or value['source_node'] != entry['source_node']
            or value['account_ref'] != entry['account_ref'] or value['peer_ref'] not in entry['peer_refs']):
        raise PermissionError('archive scope denied')
