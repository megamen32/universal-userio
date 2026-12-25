"""Durable v1 ownership claim in the existing private settings table.

A call UUID names an archive directory globally, not per tenant. Claim it
before native publication, retaining the claim on unknown commit outcomes.
The DB claim is independent of the removable file-side receipt.
"""
import json
import re

from .agentcall_archive_bridge import ArchiveConflict

PREFIX = 'agentcall_archive_owner_v1:'
FIELDS = {'schema', 'user_id', 'account_ref', 'peer_ref', 'call_id', 'fingerprint'}


def identity(entry, descriptor):
    return {'schema': 'phone-archive-v1', 'user_id': entry['user_id'],
            **{key: descriptor[key] for key in ('account_ref', 'peer_ref', 'call_id', 'fingerprint')}}


def decode(raw, call_id):
    value = json.loads(raw)
    if (not isinstance(value, dict) or set(value) != FIELDS
            or any(not isinstance(item, str) or not item for item in value.values())
            or value['schema'] != 'phone-archive-v1' or value['call_id'] != call_id
            or re.fullmatch(r'[0-9a-f]{64}', value['fingerprint']) is None
            or json.dumps(value, sort_keys=True, separators=(',', ':')) != raw):
        raise ValueError('archive ownership claim invalid')
    return value


def lookup(store, call_id):
    with store._lock:
        row = store._connection.execute('SELECT value FROM settings WHERE key=?',
                                        (PREFIX + call_id,)).fetchone()
        return decode(row[0], call_id) if row is not None else None


def claim(store, entry, descriptor):
    expected = identity(entry, descriptor)
    call_id = descriptor['call_id']
    raw = json.dumps(expected, sort_keys=True, separators=(',', ':'))
    with store._lock:
        db = store._connection
        if db.in_transaction:
            raise OSError('archive claim requires an independent durable transaction')
        previous_sync = db.execute('PRAGMA synchronous').fetchone()[0]
        # The shared store normally uses WAL/NORMAL. This particular claim
        # fences a filesystem commit, so force its WAL record to durable
        # storage before native publication; restore the ordinary policy.
        db.execute('PRAGMA synchronous=FULL')
        try:
            with db:
                db.execute('BEGIN IMMEDIATE')
                db.execute('INSERT OR IGNORE INTO settings(key,value) VALUES (?,?)',
                           (PREFIX + call_id, raw))
                prior = db.execute('SELECT value FROM settings WHERE key=?',
                                   (PREFIX + call_id,)).fetchone()
                if prior is None or prior[0] != raw:
                    raise ArchiveConflict('archive ownership claim collision')
        finally:
            db.execute(f'PRAGMA synchronous={int(previous_sync)}')
    # The transaction has committed before the native commit can expose the
    # files. Do not remove the claim on failure: native commit may be unknown.
