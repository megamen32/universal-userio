"""One durable read lease per already-claimed messenger intent.

No provider access here. A missing schedule row from the earlier journal
version may be adopted for readback, never for a background re-submission.
"""
from __future__ import annotations

LEASE_SECONDS = 120.0
BACKOFF_SECONDS = (5.0, 30.0, 120.0, 600.0, 1800.0, 7200.0)


_SCHEMA_NAMES = frozenset({
    'messenger_mutation_readback_schedule',
    'mutation_readback_due',
    'mutation_readback_pending',
})


def _schema_ready(connection):
    # sqlite_master is persisted across worker restarts. No write transaction
    # or repeated DDL is needed to check an already initialized database.
    names = {row[0] for row in connection.execute(
        "SELECT name FROM sqlite_master WHERE name IN (?,?,?)",
        tuple(sorted(_SCHEMA_NAMES)))}
    return names == _SCHEMA_NAMES


def initialize(connection):
    if _schema_ready(connection):
        return
    connection.execute('''CREATE TABLE IF NOT EXISTS messenger_mutation_readback_schedule (
        user_id TEXT NOT NULL, action_id TEXT NOT NULL,
        next_at REAL NOT NULL DEFAULT 0, checks INTEGER NOT NULL DEFAULT 0,
        lease_owner TEXT NOT NULL DEFAULT '', lease_until REAL NOT NULL DEFAULT 0,
        retry_authorized INTEGER NOT NULL DEFAULT 0,
        PRIMARY KEY(user_id,action_id))''')
    connection.execute('''CREATE INDEX IF NOT EXISTS mutation_readback_due
        ON messenger_mutation_readback_schedule(next_at,lease_until)''')
    connection.execute('''CREATE INDEX IF NOT EXISTS mutation_readback_pending
        ON messenger_mutation_readback(state,user_id,action_id)''')


def begin_write(connection, user, action_id, owner, now, retry_authorized=False):
    # The writer owns the initial lease until it starts its own readback or
    # expires after a crash. Other readers cannot poll an active submission.
    connection.execute('''INSERT OR IGNORE INTO messenger_mutation_readback_schedule
        (user_id,action_id,lease_owner,lease_until,retry_authorized)
        VALUES (?,?,?,?,?)''',(user,action_id,owner,now+LEASE_SECONDS,int(retry_authorized)))


def acquire(store, user, action_id, owner, now):
    with store._lock,store._connection:
        store._connection.execute('BEGIN IMMEDIATE')
        initialize(store._connection)
        store._connection.execute('''INSERT OR IGNORE INTO messenger_mutation_readback_schedule
            (user_id,action_id) VALUES (?,?)''',(user,action_id))
        return store._connection.execute('''UPDATE messenger_mutation_readback_schedule
            SET lease_owner=?,lease_until=?
            WHERE user_id=? AND action_id=? AND (lease_owner='' OR lease_until<=? OR lease_owner=?)
              AND EXISTS(SELECT 1 FROM messenger_mutation_readback r
                JOIN messenger_actions a ON a.user_id=r.user_id AND a.id=r.action_id
                WHERE r.user_id=? AND r.action_id=? AND r.state='pending' AND a.status='sending')''',
            (owner,now+LEASE_SECONDS,user,action_id,now,owner,user,action_id)).rowcount==1


def _due_row(connection, now):
    return connection.execute('''SELECT r.user_id,r.action_id,
            coalesce(s.retry_authorized,0) retry_authorized
        FROM messenger_mutation_readback r
        JOIN messenger_actions a ON a.user_id=r.user_id AND a.id=r.action_id
        LEFT JOIN messenger_mutation_readback_schedule s
          ON s.user_id=r.user_id AND s.action_id=r.action_id
        WHERE r.state='pending' AND a.status='sending'
          AND coalesce(s.next_at,0)<=?
          AND (coalesce(s.lease_owner,'')='' OR s.lease_until<=?)
        ORDER BY coalesce(s.next_at,0),a.created_at,r.user_id,r.action_id LIMIT 1''',
        (now,now)).fetchone()


def claim_due(store, owner, now):
    with store._lock:
        if not store._table_exists('messenger_mutation_readback'):
            return None
        connection=store._connection
        # Older databases may have a readback journal but no schedule. Perform
        # this schema migration once, serialized against other workers.
        if not _schema_ready(connection):
            with connection:
                connection.execute('BEGIN IMMEDIATE')
                initialize(connection)
        # Idle polls are entirely read-only. Another process can still write
        # while this WAL snapshot runs; it is never used as a claim by itself.
        if _due_row(connection,now) is None:
            return None
        with connection:
            connection.execute('BEGIN IMMEDIATE')
            # Recheck under the writer fence; two processes may have observed
            # the same candidate in their earlier read snapshots.
            row=_due_row(connection,now)
            if row is None:
                return None
            user,action_id=row['user_id'],row['action_id']
            connection.execute('''INSERT OR IGNORE INTO messenger_mutation_readback_schedule
                (user_id,action_id) VALUES (?,?)''',(user,action_id))
            changed=connection.execute('''UPDATE messenger_mutation_readback_schedule
                SET lease_owner=?,lease_until=? WHERE user_id=? AND action_id=?
                AND next_at<=? AND (lease_owner='' OR lease_until<=?)
                AND EXISTS(SELECT 1 FROM messenger_mutation_readback r
                    JOIN messenger_actions a ON a.user_id=r.user_id AND a.id=r.action_id
                    WHERE r.user_id=? AND r.action_id=? AND r.state='pending' AND a.status='sending')''',
                (owner,now+LEASE_SECONDS,user,action_id,now,now,user,action_id)).rowcount
            return dict(row) if changed==1 else None


def release(store, user, action_id, owner, now):
    with store._lock,store._connection:
        row=store._connection.execute('''SELECT checks FROM messenger_mutation_readback_schedule
            WHERE user_id=? AND action_id=? AND lease_owner=?''',(user,action_id,owner)).fetchone()
        if row is None:
            return
        delay=BACKOFF_SECONDS[min(row['checks'],len(BACKOFF_SECONDS)-1)]
        store._connection.execute('''UPDATE messenger_mutation_readback_schedule
            SET checks=checks+1,next_at=?,lease_owner='',lease_until=0
            WHERE user_id=? AND action_id=? AND lease_owner=?''',
            (now+delay,user,action_id,owner))


def owns(store,user,action_id,owner,now):
    with store._lock:
        return store._connection.execute('''SELECT 1 FROM messenger_mutation_readback_schedule
            WHERE user_id=? AND action_id=? AND lease_owner=? AND lease_until>?''',
            (user,action_id,owner,now)).fetchone() is not None
