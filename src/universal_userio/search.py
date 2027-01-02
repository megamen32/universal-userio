"""Persistent, user-scoped exact-first search over contacts and retained messages."""
from __future__ import annotations

import json
import re
import sqlite3
import sys
import time
import unicodedata
from collections.abc import Iterable, Iterator
from itertools import chain
from types import BuiltinFunctionType
from typing import Any, Mapping, Sequence

from .connection_visibility import chat_grants_sql
from .semantic_index import body_hash
from urllib.parse import quote
from functools import lru_cache
from .rust_core_binding import CoreBindingError, evaluate_result, store_read_evaluator

SEARCH_BACKFILL_BATCH = 1_000
# A cold disk needs milliseconds for each compared text, so the pass for typos has a time limit.
FUZZY_PAGE = 250
FUZZY_SECONDS = 2.0
FUZZY_CLOCK_ROWS = 50
COVERAGE_SECONDS = 30.0


# REMOVE_AFTER 2027-03-15: replace the Python search normalization/UDF with a native
# Rust function only after golden Unicode/phone fixtures and persisted FTS trigger
# compatibility pass. Preserve existing search indexes and message identities.
def normalize(value: object) -> str:
    text = unicodedata.normalize('NFKC', str(value or '')).casefold().replace('ё', 'е')
    # Telephone formatting and @ are presentation, not identity.
    text = re.sub(r'\+?\d[\d ()-]{5,}\d', lambda m: re.sub(r'\D', '', m[0]), text)
    return ' '.join(re.findall(r'\w+', text))


def _execute_schema(db: Any, script: str) -> None:
    # sqlite3.executescript commits implicitly; keep index creation/backfill atomic.
    statement = ""
    for char in script:
        statement += char
        if char == ";" and sqlite3.complete_statement(statement):
            db.execute(statement)
            statement = ""


# All durable schema objects installed by this initialization. The FTS shadow
# tables are SQLite-owned, not independently created by the application.
# If a migration adds another object, add it to this guard as well.
_SEARCH_INIT_OBJECTS = frozenset(
    {("table", name) for name in (
        "search_profiles", "search_index_state", "search_documents", "search_fts",
        "attachment_search_text", "attachment_search_revision", "attachment_search_fts",
    )}
    | {("index", name) for name in ("search_documents_chat", "search_documents_contact")}
    | {("trigger", f"search_{family}_{event}")
       for family in ("doc", "chat", "contact_names", "search_profiles", "message")
       for event in ("insert", "update", "delete")}
    | {("trigger", f"attachment_text_{action}") for action in (
        "insert", "delete", "replace", "remove", "change", "message_delete", "message_update",
    )}
    | {("trigger", f"attachment_revision_{table}_{event}")
       for table in ("messages", "message_attachments")
       for event in ("insert", "update", "delete")}
)


def _search_schema_ready(db: sqlite3.Connection) -> bool:
    names = sorted(name for _, name in _SEARCH_INIT_OBJECTS)
    objects = {(row[0], row[1]) for row in db.execute(
        "SELECT type,name FROM sqlite_master WHERE name IN (" + ",".join("?" for _ in names) + ")", names
    )}
    if not _SEARCH_INIT_OBJECTS.issubset(objects):
        return False
    marker = db.execute(
        "SELECT value FROM search_index_state WHERE key='text_backfill_complete'"
    ).fetchone()
    return marker is not None and type(marker[0]) is str and marker[0] in {"0", "1"}


def initialize_search(store: Any) -> None:
    db = store._connection
    db.create_function('userio_search_text', 1, normalize, deterministic=True)
    # Inspect one coherent read snapshot. A fully installed schema and its
    # persisted backfill marker need no startup writer. Existing caller
    # transactions stay owned by their caller.
    if db.in_transaction:
        ready = _search_schema_ready(db)
    else:
        db.execute("BEGIN")
        try:
            ready = _search_schema_ready(db)
        finally:
            db.rollback()
    if ready:
        return
    # Reserve the writer before taking a WAL snapshot, avoiding a failed read-to-write upgrade.
    if not db.in_transaction:
        db.execute("BEGIN IMMEDIATE")
    db.execute("SAVEPOINT userio_search_init")
    try:
        _initialize_search(store)
        _execute_schema(db, '''
          CREATE TABLE IF NOT EXISTS attachment_search_text (
            user_id TEXT NOT NULL, source TEXT NOT NULL, message_id TEXT NOT NULL,
            idx INTEGER NOT NULL, text TEXT NOT NULL,
            PRIMARY KEY(user_id,source,message_id,idx));
          CREATE TABLE IF NOT EXISTS attachment_search_revision (
            user_id TEXT NOT NULL, source TEXT NOT NULL, message_id TEXT NOT NULL,
            idx INTEGER NOT NULL, revision INTEGER NOT NULL DEFAULT 0,
            PRIMARY KEY(user_id,source,message_id,idx));
          CREATE VIRTUAL TABLE IF NOT EXISTS attachment_search_fts USING fts5(
            text, content='attachment_search_text', content_rowid='rowid', tokenize='trigram');
          CREATE TRIGGER IF NOT EXISTS attachment_text_insert AFTER INSERT ON attachment_search_text BEGIN
            INSERT INTO attachment_search_fts(rowid,text) VALUES(new.rowid,new.text); END;
          CREATE TRIGGER IF NOT EXISTS attachment_text_delete AFTER DELETE ON attachment_search_text BEGIN
            INSERT INTO attachment_search_fts(attachment_search_fts,rowid,text) VALUES('delete',old.rowid,old.text); END;
          CREATE TRIGGER IF NOT EXISTS attachment_text_replace BEFORE INSERT ON message_attachments BEGIN
            DELETE FROM attachment_search_text WHERE user_id=new.user_id AND source=new.source AND message_id=new.message_id AND idx=new.idx; END;
          CREATE TRIGGER IF NOT EXISTS attachment_text_remove AFTER DELETE ON message_attachments BEGIN
            DELETE FROM attachment_search_text WHERE user_id=old.user_id AND source=old.source AND message_id=old.message_id AND idx=old.idx; END;
          CREATE TRIGGER IF NOT EXISTS attachment_text_change AFTER UPDATE ON message_attachments BEGIN
            DELETE FROM attachment_search_text WHERE user_id=old.user_id AND source=old.source AND message_id=old.message_id AND idx=old.idx; END;
          CREATE TRIGGER IF NOT EXISTS attachment_text_message_delete AFTER DELETE ON messages BEGIN
            DELETE FROM attachment_search_text WHERE user_id=old.user_id AND source=old.source AND message_id=old.message_id; END;
          CREATE TRIGGER IF NOT EXISTS attachment_text_message_update AFTER UPDATE OF deleted_at,source,message_id ON messages BEGIN
            DELETE FROM attachment_search_text WHERE user_id=old.user_id AND source=old.source AND message_id=old.message_id; END;
        ''')
        for table in ('messages', 'message_attachments'):
            for event, ref in (('INSERT', 'new'), ('UPDATE', 'old'), ('DELETE', 'old')):
                key = f'user_id={ref}.user_id AND source={ref}.source AND message_id={ref}.message_id'
                if table == 'message_attachments':
                    key += f' AND idx={ref}.idx'
                _execute_schema(db, f'''CREATE TRIGGER IF NOT EXISTS attachment_revision_{table}_{event.lower()}
                  BEFORE {event} ON {table} BEGIN
                  UPDATE attachment_search_revision SET revision=revision+1 WHERE {key}; END;''')
    except BaseException:
        db.execute("ROLLBACK TO userio_search_init")
        db.execute("RELEASE userio_search_init")
        raise
    db.execute("RELEASE userio_search_init")


def _initialize_search(store: Any) -> None:
    db = store._connection
    db.execute('''CREATE TABLE IF NOT EXISTS search_profiles (
        user_id TEXT NOT NULL,conversation_id TEXT NOT NULL,username TEXT NOT NULL DEFAULT '',
        first_name TEXT NOT NULL DEFAULT '',last_name TEXT NOT NULL DEFAULT '',phone TEXT NOT NULL DEFAULT '',
        PRIMARY KEY(user_id,conversation_id))''')
    db.execute("""CREATE TABLE IF NOT EXISTS search_index_state (
        key TEXT PRIMARY KEY, value TEXT NOT NULL)""")
    db.execute("INSERT OR IGNORE INTO search_index_state(key,value) VALUES ('text_backfill_complete','0')")
    if db.execute("SELECT 1 FROM sqlite_master WHERE name='search_documents'").fetchone():
        return
    _execute_schema(db, '''
        CREATE TABLE search_documents (
            id INTEGER PRIMARY KEY,user_id TEXT NOT NULL,conversation_id TEXT NOT NULL,
            kind TEXT NOT NULL,message_rowid INTEGER UNIQUE,text TEXT NOT NULL);
        CREATE INDEX search_documents_chat ON search_documents(user_id,conversation_id,kind);
        CREATE UNIQUE INDEX search_documents_contact ON search_documents(user_id,conversation_id) WHERE kind='contact';
        CREATE VIRTUAL TABLE search_fts USING fts5(text,content='search_documents',content_rowid='id',tokenize='trigram');
        CREATE TRIGGER search_doc_insert AFTER INSERT ON search_documents BEGIN
          INSERT INTO search_fts(rowid,text) VALUES(new.id,new.text); END;
        CREATE TRIGGER search_doc_delete AFTER DELETE ON search_documents BEGIN
          INSERT INTO search_fts(search_fts,rowid,text) VALUES('delete',old.id,old.text); END;
        CREATE TRIGGER search_doc_update AFTER UPDATE OF text ON search_documents BEGIN
          INSERT INTO search_fts(search_fts,rowid,text) VALUES('delete',old.id,old.text);
          INSERT INTO search_fts(rowid,text) VALUES(new.id,new.text); END;
    ''')
    contact_select = '''SELECT c.user_id,c.id,'contact',userio_search_text(
        c.sender||' '||COALESCE(c.identity_id,'')||' '||COALESCE(n.name,'')||' '||
        COALESCE(p.username,'')||' '||COALESCE(p.first_name,'')||' '||COALESCE(p.last_name,'')||' '||COALESCE(p.phone,''))
        FROM conversations c LEFT JOIN contact_names n ON n.user_id=c.user_id AND n.source=c.source
        AND n.sender=CASE WHEN c.source IN ('max','phone','vk','yandex') AND c.account_ref!='' AND c.peer_id!=''
          THEN 'chat:'||c.account_ref||':'||c.peer_id ELSE c.sender END
        LEFT JOIN search_profiles p ON p.user_id=c.user_id AND p.conversation_id=c.id'''
    # Triggers cover ingress, edits, deletion, renames, profile refresh and direct SQL maintenance.
    for event, ref in [('INSERT','new'),('UPDATE OF sender,identity_id,account_ref,peer_id','new'),('DELETE','old')]:
        suffix = event.split()[0].lower()
        insert = '' if suffix == 'delete' else ('INSERT INTO search_documents(user_id,conversation_id,kind,text) '+contact_select+f' WHERE c.user_id={ref}.user_id AND c.id={ref}.id;')
        _execute_schema(db, f'''CREATE TRIGGER search_chat_{suffix} AFTER {event} ON conversations BEGIN
          DELETE FROM search_documents WHERE user_id={ref}.user_id AND conversation_id={ref}.id AND kind='contact';
          {insert} END;''')
    for table in ['contact_names','search_profiles']:
        for event, ref in [('INSERT','new'),('UPDATE','new'),('DELETE','old')]:
            where = f'c.user_id={ref}.user_id AND c.id={ref}.conversation_id' if table=='search_profiles' else f"c.user_id={ref}.user_id AND c.source={ref}.source AND (c.sender={ref}.sender OR 'chat:'||c.account_ref||':'||c.peer_id={ref}.sender)"
            _execute_schema(db, f'''CREATE TRIGGER search_{table}_{event.lower()} AFTER {event} ON {table} BEGIN
              DELETE FROM search_documents WHERE kind='contact' AND user_id={ref}.user_id AND conversation_id IN (SELECT c.id FROM conversations c WHERE {where});
              INSERT INTO search_documents(user_id,conversation_id,kind,text) {contact_select} WHERE {where}; END;''')
    for event, ref in [('INSERT','new'),('UPDATE OF body,sender,deleted_at,conversation_id','new'),('DELETE','old')]:
        suffix=event.split()[0].lower()
        insert='' if suffix=='delete' else '''INSERT INTO search_documents(user_id,conversation_id,kind,message_rowid,text)
          SELECT new.user_id,new.conversation_id,'message',new.rowid,userio_search_text(new.body||' '||new.sender) WHERE new.deleted_at IS NULL;'''
        _execute_schema(db, f'''CREATE TRIGGER search_message_{suffix} AFTER {event} ON messages BEGIN
          DELETE FROM search_documents WHERE message_rowid={ref}.rowid; {insert} END;''')
    # Existing rows are deliberately backfilled by the bounded maintenance
    # worker below. Keeping startup schema creation separate from FTS population
    # prevents one multi-gigabyte WAL transaction on a populated database.

def backfill_search(store: Any, *, limit: int = SEARCH_BACKFILL_BATCH) -> dict[str, int | bool]:
    """Populate legacy search rows in bounded, restartable transactions."""
    # One bounded batch with no network call: keep it under the lock so
    # "SELECT changes()" reports this batch and not another thread's write.
    with store._lock:
        db = store._connection
        limit = max(1, min(int(limit), 10_000))
        state = db.execute(
            "SELECT value FROM search_index_state WHERE key='text_backfill_complete'"
        ).fetchone()
        if state is not None and str(state[0]) == "1":
            return {"inserted": 0, "complete": True}
        contact_select = """SELECT c.user_id,c.id,'contact',userio_search_text(
            c.sender||' '||COALESCE(c.identity_id,'')||' '||COALESCE(n.name,'')||' '||
            COALESCE(p.username,'')||' '||COALESCE(p.first_name,'')||' '||
            COALESCE(p.last_name,'')||' '||COALESCE(p.phone,''))
            FROM conversations c LEFT JOIN contact_names n
              ON n.user_id=c.user_id AND n.source=c.source AND n.sender=
              CASE WHEN c.source IN ('max','phone','vk','yandex') AND c.account_ref!='' AND c.peer_id!=''
                THEN 'chat:'||c.account_ref||':'||c.peer_id ELSE c.sender END
            LEFT JOIN search_profiles p
              ON p.user_id=c.user_id AND p.conversation_id=c.id"""
        db.execute(
            "INSERT INTO search_documents(user_id,conversation_id,kind,text) " + contact_select
            + " WHERE NOT EXISTS (SELECT 1 FROM search_documents d WHERE d.user_id=c.user_id "
              "AND d.conversation_id=c.id AND d.kind='contact') LIMIT ?",
            (limit,),
        )
        inserted = int(db.execute("SELECT changes()").fetchone()[0])
        remaining = limit - inserted
        if remaining:
            db.execute(
                """INSERT INTO search_documents(
                    user_id,conversation_id,kind,message_rowid,text)
                SELECT m.user_id,m.conversation_id,'message',m.rowid,
                       userio_search_text(m.body||' '||m.sender)
                  FROM messages m
                 WHERE m.deleted_at IS NULL
                   AND NOT EXISTS (
                       SELECT 1 FROM search_documents d
                        WHERE d.message_rowid=m.rowid)
                 ORDER BY m.rowid
                 LIMIT ?""",
                (remaining,),
            )
            inserted += int(db.execute("SELECT changes()").fetchone()[0])
        complete = inserted < limit
        if complete:
            db.execute(
                "UPDATE search_index_state SET value='1' WHERE key='text_backfill_complete'"
            )
        db.commit()
    return {"inserted": inserted, "complete": complete}


def save_profile(store: Any, user_id: str, conversation_id: str, profile: dict) -> None:
    fields = tuple(str(profile.get(k) or '')[:256] for k in ('username','first_name','last_name','phone'))
    if not any(fields):
        return
    with store._lock:
        store._connection.execute('''INSERT INTO search_profiles(user_id,conversation_id,username,first_name,last_name,phone)
          VALUES (?,?,?,?,?,?) ON CONFLICT(user_id,conversation_id) DO UPDATE SET
          username=excluded.username,first_name=excluded.first_name,last_name=excluded.last_name,phone=excluded.phone
          WHERE (username,first_name,last_name,phone)!=(excluded.username,excluded.first_name,excluded.last_name,excluded.phone)''',
          (user_id,conversation_id,*fields))


def _distance(a: str, b: str, maximum: int, *, evaluator=None) -> int:
    """Bounded Damerau edit distance: includes adjacent swapped characters."""
    if evaluator is not None:
        # Negative legacy bounds return maximum+1 before comparing text.
        if maximum < 0:
            return maximum + 1
        # Any bound above the maximum possible distance is equivalent.
        bound = min(int(maximum), max(len(a), len(b)))
        result = evaluate_result(evaluator, "search.edit_distance",
                                 {"a": a, "b": b, "maximum": bound})
        if (type(result) is not dict or set(result) != {"distance"}
                or type(result["distance"]) is not int or result["distance"] < 0):
            raise CoreBindingError()
        return result["distance"]
    # REMOVE_AFTER 2027-03-31: retire duplicate Python edit-distance loop
    # after compiled search ranking parity and the selected core cutover.
    if abs(len(a)-len(b))>maximum:
        return maximum+1
    previous=list(range(len(b)+1)); before=None
    for i,x in enumerate(a,1):
        row=[i]
        for j,y in enumerate(b,1):
            value=min(row[-1]+1,previous[j]+1,previous[j-1]+(x!=y))
            if before is not None and i>1 and j>1 and x==b[j-2] and a[i-2]==y:
                value=min(value,before[j-2]+1)
            row.append(value)
        if min(row)>maximum:
            return maximum+1
        before,previous=previous,row
    return previous[-1]


def _validated_native_fuzzy_score(evaluator, tokens, exact, candidates) -> int | None:
    result = evaluate_result(evaluator, "search.fuzzy_score",
                             {"tokens": list(tokens), "exact": list(exact),
                              "words": list(candidates)})
    if type(result) is not dict or set(result) != {"score"}:
        raise CoreBindingError()
    score = result["score"]
    if score is not None and (type(score) is not int or score <= 0
                              or score == 99 or score > 2 * len(tokens)):
        raise CoreBindingError()
    return score


def _selected_query_native_fuzzy_score(evaluator):
    """Memoize only the actual selected PyO3 module's pure evaluator.

    Explicit byte-evaluator injections retain their per-row invocation contract.
    Matching a Python fixture's name or module attribute is not sufficient.
    """
    module = sys.modules.get("_userio_core")
    if (isinstance(evaluator, BuiltinFunctionType)
            and module is not None
            and getattr(module, "__name__", None) == "_userio_core"
            and evaluator.__module__ == "_userio_core"
            and evaluator.__name__ == "evaluate"
            and evaluator.__self__ is module
            and getattr(module, "evaluate", None) is evaluator):
        return _query_native_fuzzy_score(evaluator)
    return None


def _query_native_fuzzy_score(evaluator):
    """Reuse only strictly validated pure Rust results in one search query.

    The cache is bound to the selected evaluator and complete prepared command
    payload, after the normal scoped row selection. It never interprets scores
    in Python, caches exceptions, or shares values between queries. Large keys
    bypass the cache, preserving the original native validation and execution.
    """
    if evaluator is None:
        return None

    @lru_cache(maxsize=256)
    def cached(tokens, exact, candidates):
        return _validated_native_fuzzy_score(evaluator, tokens, exact, candidates)

    def evaluate(current, tokens, exact, candidates):
        if current is not evaluator:
            raise CoreBindingError()
        if (len(tokens) <= 128 and sum(map(len, tokens)) <= 256
                and len(candidates) <= 64 and sum(map(len, candidates)) <= 2048):
            return cached(tokens, exact, candidates)
        return _validated_native_fuzzy_score(evaluator, tokens, exact, candidates)

    return evaluate


def _fuzzy_score(tokens: Sequence[str], text: str, words: Sequence[str], *,
                 evaluator=None, near=None, native_score=None) -> int | None:
    """Shared candidate score; Python owns the existing lexical preparation.

    The caller prepares normalized indexed text and its words. Only already-
    scoped candidate words and exact-hit flags cross the pure command boundary.
    """
    exact = [token in text for token in tokens]
    if evaluator is not None:
        # Words outside even the widest native distance bound cannot affect
        # a minimum. Keep irrelevant body text out of the command envelope.
        lengths = {length for token, matched in zip(tokens, exact) if not matched
                   for length in range(max(0, len(token) - 2), len(token) + 3)}
        candidates = sorted({word for word in words if len(word) in lengths})
        if native_score is not None:
            return native_score(evaluator, tuple(tokens), tuple(exact), tuple(candidates))
        return _validated_native_fuzzy_score(evaluator, tokens, exact, candidates)

    # REMOVE_AFTER 2027-03-31: remove the duplicate Python candidate score
    # after compiled search-ranking parity and selected core cutover.
    if near is None:
        near = _distance
    candidates = set(words)
    score = 0
    for token, matched in zip(tokens, exact):
        if matched:
            continue
        maximum = 2 if len(token) >= 9 else 1
        if len(token) < 4:
            return None
        best = min((near(token, word, maximum) for word in candidates
                    if abs(len(word) - len(token)) <= maximum), default=99)
        if best > maximum:
            return None
        score += best
    return score if score not in (0, 99) else None


def source_clause(source: str) -> str:
    """Platform families accept their per-account variants too."""
    if source in {'mail', 'email', 'gmail'}:
        return "(c.source IN ('mail','email','gmail') OR c.source LIKE 'gmail:%' OR c.source LIKE 'email:%')"
    if source == 'matrix':
        return "(c.source='matrix' OR c.source LIKE 'matrix:%')"
    return 'c.source=?'


def conversation_filter(conversation_ids: Sequence[str]) -> tuple[str, list[object]]:
    """Server-side prefilter. An empty allow-list means the whole owner scope."""
    ids = [str(value).strip() for value in conversation_ids if str(value).strip()][:100]
    if not ids:
        return '', []
    return 'c.id IN (%s)' % ','.join('?' * len(ids)), ids


def _chat_conditions(*, conversation_ids=(), excluded_chats=(), chat_grants=None):
    if conversation_ids:
        yield conversation_filter(conversation_ids)
    if excluded_chats:
        yield "c.id NOT IN (SELECT value FROM json_each(?))", [json.dumps(sorted(excluded_chats))]
    if chat_grants is not None:
        clause, payload = chat_grants_sql(chat_grants)
        yield clause, [payload]


def _apply_chat_scope(where, args, **scope):
    for clause, bindings in _chat_conditions(**scope):
        if clause:
            where.append(clause)
            args.extend(bindings)


def _canonical_chat_scope(uid, source, account_ref, **scope):
    where = ["c.user_id=?", "NOT EXISTS (SELECT 1 FROM phone_conversation_aliases a"
             " WHERE a.user_id=c.user_id AND a.old_id=c.id)"]
    args = [uid]
    if source:
        clause = source_clause(source)
        where.append(clause)
        if clause == 'c.source=?':
            args.append(source)
    if account_ref:
        where.append('c.account_ref=?')
        args.append(account_ref)
    _apply_chat_scope(where, args, **scope)
    return where, args


def _scoped_semantic_ids(store, uid, source, account_ref, **scope):
    where, args = _canonical_chat_scope(uid, source, account_ref, **scope)
    with store._read_connection() as db:
        return [row[0] for row in db.execute(
            "SELECT c.id FROM conversations c WHERE " + " AND ".join(where), args
        )]


def deep_link(conversation_id: str, message_id: str = '', base_url: str = '') -> str:
    """Working link to the exact source message inside UserIO."""
    link = f"{(base_url or 'https://msg.bezrabotnyi.com').rstrip('/')}/app/chat/{quote(str(conversation_id))}"
    return f"{link}?m={quote(str(message_id))}" if message_id else link


def provider_link(row: Mapping[str, Any]) -> str:
    """Provider link only where the platform genuinely supports one."""
    if str(row.get('source') or '') != 'telegram':
        return ''
    username = str(row.get('peer_username') or '').lstrip('@')
    if username and username.replace('_', '').isalnum():
        return f"https://t.me/{username}"
    return ''


MESSAGE_COLUMNS = '''SELECT d.id AS document_id,c.id AS conversation_id,d.message_rowid,
      m.message_id,m.body,m.received_at,c.source,c.sender,c.account_ref,c.peer_id,
      c.conversation_kind,m.direction,m.provider_thread_id,m.provider_reply_to,'' AS sender_name,
      COALESCE(p.username,'') AS peer_username,
      COALESCE(NULLIF((SELECT name FROM contact_names x WHERE x.user_id=c.user_id
        AND x.source=c.source AND x.sender=c.sender AND x.is_explicit=1),''),
        NULLIF(trim(COALESCE(p.first_name,'')||' '||COALESCE(p.last_name,'')),''),
        NULLIF('@'||p.username,'@'),NULLIF(p.phone,''),NULLIF(n.name,''),'') AS display_name'''
MESSAGE_JOINS = ''' JOIN conversations c ON c.id=d.conversation_id AND c.user_id=d.user_id
    JOIN messages m ON m.rowid=d.message_rowid AND m.user_id=d.user_id
    LEFT JOIN search_profiles p ON p.user_id=c.user_id AND p.conversation_id=c.id
    LEFT JOIN contact_names n ON n.user_id=c.user_id AND n.source=c.source AND n.sender=
      CASE WHEN c.source IN ('max','phone','vk','yandex') AND c.account_ref!='' AND c.peer_id!=''
      THEN 'chat:'||c.account_ref||':'||c.peer_id ELSE c.sender END'''

_CHANNELS = {'gmail', 'mail', 'email', 'telegram', 'vk', 'max', 'sms', 'chatgpt', 'whatsapp', 'matrix'}


def _provider_id(account_ref: str, message_id: str) -> str:
    """Numeric provider id of a stored scoped message id, when it has one."""
    prefix = f"{account_ref}|" if account_ref else ""
    if prefix and message_id.startswith(prefix):
        remainder = message_id[len(prefix):]
        return remainder.rsplit(":", 1)[1] if ":" in remainder else remainder
    return ""


MESSAGE_SELECT = MESSAGE_COLUMNS + ' FROM search_documents d' + MESSAGE_JOINS


def _hit(store: Any, uid: str, row: Mapping[str, Any], *, kind: str, score: float,
         base_url: str = '') -> dict[str, Any]:
    """One search result: provenance, who wrote it, and a working link.

    ``sender`` is the chat counterpart, which is *not* the author of an outgoing
    message. ``author`` and ``direction`` come from the canonical projection, so
    a source-backed answer can never put the owner's own words in someone else's
    mouth.
    """
    from .source_projection import canonical_author, canonical_source, routing_for
    from .rust_core_binding import store_read_evaluator

    evaluator = store_read_evaluator(store)

    body = str(row['body'] or '')
    conversation_id = str(row['conversation_id'])
    message_id = str(row['message_id'] or '')
    account_ref = str(row['account_ref'] or '')
    source = str(row['source'])
    channel = source.partition(':')[0] if source.partition(':')[0] in _CHANNELS else source
    direction = str(row['direction'] or 'incoming')
    # The same provider metadata the messenger API reads: a group or a reply
    # carries its real author only there, never in the chat title.
    routing = routing_for(store.attachments_for_message(source=source, message_id=message_id,
                                                        user_id=uid))
    author = canonical_author(
        channel=channel, account_ref=account_ref,
        conversation_kind=str(row['conversation_kind'] or ''), peer_id=str(row['peer_id'] or ''),
        direction=direction, sender=str(row['sender']),
        sender_name=str(row['sender_name'] or ''), routing=routing, evaluator=evaluator)
    coordinates = canonical_source(
        account_ref=account_ref, conversation_id=conversation_id, peer_id=str(row['peer_id'] or ''),
        conversation_kind=str(row['conversation_kind'] or ''), channel=channel,
        message_id=message_id, provider_message_id=_provider_id(account_ref, message_id),
        direction=direction, routing=routing,
        thread_id=str(row['provider_thread_id'] or ''),
        reply_to=str(row['provider_reply_to'] or ''), evaluator=evaluator)
    snippet = body
    if channel == 'gmail' and re.search(r'<(?:!doctype|html|head|body|div|p|table|span)(?:\s|>)', body, re.I):
        from .channels.gmail import html_to_accessible_text
        # Render the retained email's visible text before clipping, so a long
        # HTML header cannot turn a source preview into markup or stylesheet.
        snippet = html_to_accessible_text(body[:128000]) or 'HTML-письмо — откройте исходник'
    return {
        'conversation_id': conversation_id, 'message_id': message_id,
        'source': source, 'channel': channel, 'account_ref': account_ref,
        'peer_id': str(row['peer_id'] or ''), 'sender': str(row['sender']),
        'display_name': str(row['display_name'] or ''), 'received_at': row['received_at'],
        'direction': direction, 'author': author,
        'provider_message_id': coordinates['provider_message_id'],
        'thread_id': coordinates['thread_id'],
        'reply_to_provider_message_id': coordinates['reply_to_provider_message_id'],
        'snippet': snippet[:300], 'match_type': kind, 'score': round(float(score), 6),
        'deep_link': deep_link(conversation_id, message_id, base_url),
        'provider_link': provider_link(row),
    }


def _message_scope(store: Any, *, user_id: str, source: str | None, account_ref: str | None,
                   conversation_ids: Sequence[str], excluded_chats=(), chat_grants=None) -> tuple[list[str], list[object]]:
    chat_where, chat_args = _canonical_chat_scope(
        user_id, source, account_ref, conversation_ids=conversation_ids,
        excluded_chats=excluded_chats, chat_grants=chat_grants,
    )
    # Resolve each canonical conversation once, rather than doing the same
    # access and alias lookups for every matching FTS document on a broad
    # query. Keep the live message's conversation and owner binding explicit.
    where = ['d.user_id=?', 'm.user_id=?', "d.kind='message'", 'm.deleted_at IS NULL',
             'm.conversation_id=d.conversation_id',
             'd.conversation_id IN (SELECT c.id FROM conversations c WHERE '
             + ' AND '.join(chat_where) + ')']
    return where, [user_id, user_id, *chat_args]


def _fts_terms(tokens: Sequence[str], *, evaluator=None) -> tuple[str, str]:
    """Bound MATCH values only; the caller owns SQL clauses and scope."""
    if evaluator is not None:
        result = evaluate_result(evaluator, "search.fts_terms", {"tokens": list(tokens)})
        if type(result) is not dict or set(result) != {"exact", "fuzzy"}:
            raise CoreBindingError()
        exact, fuzzy = result["exact"], result["fuzzy"]
        if (type(exact) is not str or type(fuzzy) is not str
                or bool(exact) != any(len(token) >= 3 for token in tokens)
                or bool(fuzzy) != any(len(token) >= 6 for token in tokens)):
            raise CoreBindingError()
        return exact, fuzzy

    # REMOVE_AFTER 2027-03-31: retire duplicate Python MATCH parameter
    # projection after compiled search query parity and selected core cutover.
    quoted = lambda token: '"' + token.replace('"', '""') + '"'
    indexed = [token for token in tokens if len(token) >= 3]
    trigrams = {token[index:index + 3] for token in tokens if len(token) >= 6
                for index in range(len(token) - 2)}
    return ' AND '.join(map(quoted, indexed)), ' OR '.join(map(quoted, sorted(trigrams)))


def _exact_document_ids(tokens: Sequence[str], exact_match: str, user_id: str,
                        include_attachments: bool) -> tuple[str, list[object]]:
    # IN already deduplicates message/attachment hits.
    indexed = bool(exact_match)
    holds = lambda column: ''.join(f' AND instr({column},?)>0' for _ in tokens)
    source = ('search_fts f CROSS JOIN search_documents t ON t.id=f.rowid'
              if indexed else 'search_documents t')
    match = 'search_fts MATCH ? AND ' if indexed else ''
    found = f"SELECT t.id FROM {source} WHERE {match}t.user_id=?" + holds('t.text')
    args: list[object] = [*([exact_match] if indexed else []), user_id, *tokens]
    if include_attachments:
        source = ('attachment_search_fts f CROSS JOIN attachment_search_text a ON a.rowid=f.rowid'
                  if indexed else 'attachment_search_text a')
        match = 'attachment_search_fts MATCH ? AND ' if indexed else ''
        found += (f" UNION ALL SELECT t.id FROM {source}"
                  " CROSS JOIN messages x ON x.user_id=a.user_id AND x.source=a.source AND x.message_id=a.message_id"
                  " CROSS JOIN search_documents t ON t.message_rowid=x.rowid"
                  f" WHERE {match}a.user_id=?" + holds('a.text'))
        args += [*([exact_match] if indexed else []), user_id, *tokens]
    return found, args


def _exact_message_rows(store: Any, where: list[str], args: list[object],
                         tokens: Sequence[str], *, offset: int, limit: int, db: Any,
                         include_attachments: bool = False, exact_match: str | None = None) -> list[Any]:
    # Page the narrow, scoped candidates before hydrating message metadata.
    if exact_match is None:
        exact_match, _ = _fts_terms(tokens, evaluator=store_read_evaluator(store))
    found, text_args = _exact_document_ids(tokens, exact_match, str(args[0]), include_attachments)
    # The unary plus keeps the planner on the found documents.
    scope = ' AND '.join(where).replace('d.user_id=?', '+d.user_id=?').replace('m.user_id=?', '+m.user_id=?')
    return db.execute(
        'WITH page AS (SELECT d.id FROM search_documents d'
        ' CROSS JOIN messages m ON m.rowid=d.message_rowid AND m.user_id=d.user_id'
        ' WHERE d.id IN (' + found + ') AND ' + scope
        + ' ORDER BY m.received_at DESC,d.id DESC LIMIT ? OFFSET ?) '
        + MESSAGE_COLUMNS + ' FROM page CROSS JOIN search_documents d ON d.id=page.id'
        + MESSAGE_JOINS
        + ' ORDER BY m.received_at DESC,d.id DESC',
        [*text_args, *args, limit, offset]).fetchall()


def _fuzzy_message_rows(store: Any, where: list[str], args: list[object], tokens: Sequence[str],
                        *, offset: int, limit: int, seen: set[int], db: Any,
                        fuzzy_match: str | None = None) -> list[tuple[dict[str, Any], float]]:
    """Typo-tolerant pass over the same rows, ranked and paged.

    The most similar texts are compared first: the trigram index ranks them by
    the parts they share with the query. Words too short for that index are
    looked for in the newest messages. The number of compared texts and
    the time are limited, so a typo in a common word of a long history may
    still be missed.
    """
    evaluator = store_read_evaluator(store)
    if fuzzy_match is None:
        _, fuzzy_match = _fts_terms(tokens, evaluator=evaluator)
    near = lru_cache(maxsize=32768)(_distance)
    deadline = time.monotonic() + FUZZY_SECONDS
    ranked_ids = [int(row[0]) for row in _rows_until(
        deadline, db, 'SELECT rowid FROM search_fts WHERE search_fts MATCH ? ORDER BY rank',
        (fuzzy_match,))] if fuzzy_match else []
    # The messages themselves are read only for the answer: that is a slow disk read for each.
    # An edited or a deleted message has no document with the old text.
    scope = [clause for clause in where if not clause.startswith('m.')]
    texts = ('SELECT d.id AS id,d.message_rowid AS message_rowid,d.text AS text'
             ' FROM search_documents d'
             ' WHERE ' + ' AND '.join(scope).replace('d.user_id=?', '+d.user_id=?'))
    found: list[tuple[int, int, int]] = []
    scope_args = [args[0], *args[2:]]
    left = 2_000 * max(4, min(64, 2 + (offset + limit) // 50))
    taken = 0
    cursor = None
    while len(found) < offset + limit and left > 0 and time.monotonic() < deadline:
        size = min(FUZZY_PAGE, left)
        if fuzzy_match:
            page = ranked_ids[taken:taken + FUZZY_PAGE]
            taken += len(page)
            if not page:
                break
            rows = _rows_until(deadline, db, texts + ' AND d.id IN (SELECT value FROM json_each(?))',
                               [*scope_args, json.dumps(page)])
        else:
            older = ' AND d.id<?' if cursor is not None else ''
            rows = _rows_until(deadline, db, texts + older + ' ORDER BY d.id DESC LIMIT ?',
                               [*scope_args, *([cursor] if older else []), size])
            if not rows:
                break
            cursor = int(rows[-1]['id'])
        left -= len(rows)
        for row in rows:
            if int(row['message_rowid']) in seen:
                continue
            text = str(row['text'])
            score = (_typo_score(text, tokens, near) if evaluator is None else
                     _fuzzy_score(tokens, text, text.split(), evaluator=evaluator, near=near))
            if score:
                found.append((score, -int(row['id']), int(row['id'])))
        if not fuzzy_match and len(rows) < size:
            break
    page = sorted(found)[offset:offset + limit]
    scores = {document: score for score, _, document in page}
    rows = {int(row['document_id']): dict(row) for row in db.execute(
        MESSAGE_SELECT + ' WHERE d.id IN (SELECT value FROM json_each(?)) AND '
        + ' AND '.join(where).replace('d.user_id=?', '+d.user_id=?').replace('m.user_id=?', '+m.user_id=?'),
        [json.dumps(list(scores)), *args])}
    return [(rows[document], 1.0 / (1.0 + score)) for document, score in scores.items() if document in rows]


def _rows_until(deadline: float, db: Any, sql: str, values: Sequence[object]) -> list[Any]:
    """The rows of one query that were read before the deadline."""
    rows: list[Any] = []
    db.set_progress_handler(lambda: time.monotonic() > deadline, 100)
    try:
        rows.extend(db.execute(sql, values))
    except sqlite3.OperationalError as error:
        if time.monotonic() <= deadline or 'interrupted' not in str(error):
            raise
    finally:
        db.set_progress_handler(None, 0)
    return rows


def _newest_pages(read: Any, size: int) -> Iterator[list[Any]]:
    """Pages of read(before_id), newest first; a short page is the last one."""
    before = 2 ** 63 - 1
    while True:
        rows = read(before)
        if rows:
            yield rows
        if len(rows) < size:
            return
        before = int(rows[-1]['id'])


def _rank_page(rows: Iterable[Any], found: dict[str, Any], skip: set[str], *,
               score: Any, expired: Any) -> bool:
    """Keep the best row per conversation in found; False when the time ran out."""
    for index, row in enumerate(rows):
        if index % FUZZY_CLOCK_ROWS == 0 and expired():
            return False
        conversation = str(row['conversation_id'])
        if conversation in skip:
            continue
        distance = score(row['text'])
        if distance is None:
            continue
        rank = (distance, 0 if row['kind'] == 'contact' else 1, -float(row['received_at'] or row['updated_at']))
        if conversation not in found or rank < found[conversation][0]:
            found[conversation] = (rank, dict(row))
    return True


def _typo_score(text: str, tokens: Sequence[str], near: Any) -> int:
    """Edits that turn the text into a match; 0 for an exact one and for none."""
    words = set(text.split())
    score = 0
    for token in tokens:
        if token in text:
            continue
        if len(token) < 4:
            return 0
        maximum = 2 if len(token) >= 9 else 1
        best = min((near(token, word, maximum) for word in words
                    if abs(len(word) - len(token)) <= maximum), default=maximum + 1)
        if best > maximum:
            return 0
        score += best
    return score


def text_coverage(store: Any, *, user_id: str) -> dict[str, Any]:
    with store._read_connection() as db:
        messages = db.execute(
            "SELECT COUNT(*) FROM messages WHERE user_id=? AND deleted_at IS NULL"
            " AND length(trim(coalesce(body,'')))>0", (user_id,)).fetchone()[0]
        conversations = db.execute(
            "SELECT COUNT(*) FROM conversations WHERE user_id=?", (user_id,)).fetchone()[0]
    return {"messages": int(messages), "conversations": int(conversations), "exact": True}


# REMOVE_AFTER 2027-03-31: retire the Python message/conversation query execution
# boundary after Rust read parity (scope, ranking, paging, live-row revalidation,
# coverage and semantic fallback). Preserve the current SQLite/Qdrant namespaces.
def search_messages(store: Any, query: str, *, source: str | None = None, account_ref: str | None = None,
                    limit: int = 50, user_id: str | None = None, match_type: str = 'all',
                    offset: int = 0, conversation_ids: Sequence[str] = (), mode: str = 'text',
                    base_url: str = '', excluded_chats=(), chat_grants=None) -> dict[str, Any]:
    """Message-level search over the whole retained history.

    One hit per matching message, so no conversation grouping can hide a match.
    The ``conversation_ids`` allow-list is applied inside the query and every row
    is re-read from the live message table, so deleted or edited text is never
    emitted from an index.
    """
    from . import semantic_index

    text = normalize(query)[:256]
    tokens = text.split()
    uid = store._user(user_id)
    limit = max(1, min(int(limit), 200))
    offset = max(0, int(offset))
    # Coverage counts are owner-wide; do not report them for a restricted view.
    restricted = chat_grants is not None or bool(excluded_chats)
    coverage = {} if restricted else search_coverage_payload(store, user_id=uid, conversation_ids=conversation_ids)
    if not tokens or len(text) < 2:
        return {'results': [], 'coverage': coverage, 'mode_used': 'none', 'semantic': {'available': False}}

    where, args = _message_scope(store, user_id=uid, source=source, account_ref=account_ref,
                                 conversation_ids=conversation_ids, excluded_chats=excluded_chats,
                                 chat_grants=chat_grants)
    selected: list[tuple[dict[str, Any], str, float]] = []
    seen: set[int] = set()
    if mode in {'text', 'hybrid'}:
        exact_match, fuzzy_match = _fts_terms(tokens, evaluator=store_read_evaluator(store))
        with store._read_connection() as db:
            rows = _exact_message_rows(store, where, args, tokens, offset=offset, limit=limit, db=db,
                                       exact_match=exact_match,
                                       include_attachments=store.capability_enabled('download', user_id=uid))
            selected += [(dict(row), 'exact', 1.0) for row in rows]
            seen |= {int(row['message_rowid']) for row in rows}
            # Exact hits stand first, so a full page of them leaves no place for others.
            if match_type != 'exact' and len(rows) < limit:
                for row, score in _fuzzy_message_rows(store, where, args, tokens, offset=offset,
                                                      limit=limit, seen=seen, db=db, fuzzy_match=fuzzy_match):
                    selected.append((row, 'fuzzy', score))

    semantic = {'available': False, 'reason': 'not_requested'}
    settings = semantic_index.resolve_settings(store, user_id=uid)
    if mode in {'semantic', 'hybrid'}:
        semantic = {'available': False, 'reason': 'not_configured'}
        if settings.enabled and settings.configured():
            try:
                eligible = _scoped_semantic_ids(
                    store, uid, source, account_ref, conversation_ids=conversation_ids,
                    excluded_chats=excluded_chats, chat_grants=chat_grants,
                ) if restricted else conversation_ids
                eligible_ids = set(eligible) if restricted else set()
                candidates = [] if restricted and not eligible else semantic_index.search(
                    store, settings, query, user_id=uid, conversation_ids=eligible,
                    limit=min(200, (offset + limit) * 3))
                # Paging applies to the merged, ranked answer, so a deep page
                # must not repeat the candidates the caller already saw.
                fresh = [candidate for candidate in candidates
                         if int(candidate['message_rowid']) not in seen]
                for candidate in fresh[offset:offset + limit]:
                    row = _live_message(store, uid, int(candidate['message_rowid']), account_ref,
                                        expect_hash=str(candidate.get('body_sha256') or ''),
                                        excluded_chats=excluded_chats, chat_grants=chat_grants)
                    if restricted and row is not None and row['conversation_id'] not in eligible_ids:
                        continue
                    if row is None:
                        continue
                    rowid = int(row['message_rowid'])
                    if rowid in seen:
                        continue
                    selected.append((row, 'semantic', float(candidate['score'])))
                    seen.add(rowid)
                semantic = {'available': True, 'reason': '', 'dimensions': settings.dimensions,
                            'model': settings.embedding_model, 'candidates': len(candidates)}
            except semantic_index.SemanticUnavailable as error:
                semantic = {'available': False, 'reason': error.reason}
    order = {'exact': 0, 'semantic': 1, 'fuzzy': 2}
    selected.sort(key=lambda item: (order.get(item[1], 3), -item[2]))
    results = [_hit(store, uid, row, kind=kind, score=score, base_url=base_url)
               for row, kind, score in selected[:limit]]
    return {'results': results, 'coverage': coverage, 'mode_used': _mode_used(semantic, mode, selected),
            'semantic': semantic}


def _live_message(store: Any, uid: str, message_rowid: int, account_ref: str | None, *,
                  expect_hash: str = '', excluded_chats=(), chat_grants=None) -> dict[str, Any] | None:
    """Re-read one candidate under the permissions that apply right now.

    The index contributes identity only. A candidate is emitted only when the
    live row still exists, is not deleted, belongs to this user and conversation,
    still carries the text that was indexed, and its account is still enabled
    for reading. Anything else is dropped and, when the text moved on, queued
    for re-indexing.
    """
    where = ['m.rowid=?', 'm.user_id=?', 'm.deleted_at IS NULL']
    args = [message_rowid, uid]
    if account_ref:
        where.append('c.account_ref=?')
        args.append(account_ref)
    _apply_chat_scope(where, args, excluded_chats=excluded_chats, chat_grants=chat_grants)
    with store._lock:
        row = store._connection.execute(
            MESSAGE_SELECT + ' WHERE ' + ' AND '.join(where), args).fetchone()
    if row is None:
        return None
    if expect_hash and body_hash(str(row['body'] or '')) != expect_hash:
        # The text changed after indexing: this ranking no longer describes it.
        from .semantic_index import enqueue_refresh
        enqueue_refresh(store, uid, message_rowid)
        store._connection.commit()
        return None
    if not _account_readable(store, uid, str(row['account_ref'] or '')):
        return None
    return dict(row)


def _account_readable(store: Any, uid: str, account_ref: str) -> bool:
    """Revoked or disabled scope never reaches a result."""
    if not account_ref:
        return True
    return any(str(item['id']) == account_ref and item['enabled']
               and 'read' in (item['capabilities'] or ())
               for item in store.accounts(user_id=uid))


def _mode_used(semantic: Mapping[str, Any], requested: str,
               selected: Sequence[tuple[Any, str, float]] = ()) -> str:
    """What actually answered this call: text, semantic, or both."""
    kinds = {kind for _, kind, _ in selected}
    if requested == 'text':
        return 'text'
    if not semantic.get('available'):
        return 'text'
    if requested == 'hybrid' and 'exact' in kinds and 'semantic' in kinds:
        return 'hybrid'
    return 'semantic' if 'semantic' in kinds else 'text'


PUBLIC_WEB_URL = "https://msg.bezrabotnyi.com"
INDEX_STEP_BUDGET_SECONDS = 240


def search_coverage_payload(store: Any, *, user_id: str,
                           conversation_ids: Sequence[str] = ()) -> dict[str, Any]:
    """Coverage the caller receives with every answer.

    Text coverage is the retained history that exact search can reach. Semantic
    coverage is the derived ledger: what is really indexed, what is still owed
    and what failed, both globally and for the conversations actually requested.
    Counting walks the whole history, so the numbers are kept for a short time
    and ``age_seconds`` in repeated ones says how old they are.
    """
    from . import semantic_index

    settings = semantic_index.resolve_settings(store, user_id=user_id)
    fingerprint = semantic_index.config_fingerprint(settings) if settings.configured() else ''
    scope = [str(value).strip() for value in conversation_ids if str(value).strip()][:100]
    kept = store.__dict__.setdefault('_search_coverage', {})

    def counted(kind: str, count: Any) -> dict[str, Any]:
        key = (kind, user_id, fingerprint, tuple(scope) if kind == 'scope' else ())
        at, value = kept.get(key, (None, None))
        now = time.monotonic()
        if at is None or now - at >= COVERAGE_SECONDS:
            for old in [k for k, (then, _) in list(kept.items()) if now - then >= COVERAGE_SECONDS]:
                kept.pop(old, None)
            value = count()
            kept[key] = (now, value)
            return dict(value)
        return {**value, 'age_seconds': int(now - at)}

    payload: dict[str, Any] = {'text': counted('text', lambda: text_coverage(store, user_id=user_id))}
    if fingerprint:
        payload['semantic'] = counted('semantic', lambda: semantic_index.status(store, user_id=user_id))
        if scope:
            payload['scope'] = counted('scope', lambda: semantic_index.status(
                store, user_id=user_id, conversation_ids=scope))
    return payload


def run_search_index(service: Any, payload: Mapping[str, Any] | None = None, *,
                     user_id: str | None = None) -> dict[str, Any]:
    """One bounded, resumable index slice: drain live edits, then advance.

    The caller decides how often to run it. Nothing here blocks longer than the
    step budget, and every slice records its own checkpoint, so a restart or a
    cancelled run continues instead of starting over.
    """
    from . import semantic_index

    store = service._store
    payload = payload or {}
    uid = store._user(user_id)
    settings = semantic_index.resolve_settings(store, user_id=uid)
    if not settings.enabled or not settings.configured():
        return {**semantic_index.status(store, user_id=uid, settings=settings), "ran": False,
                "reason": "not_configured", "text_only": True}
    # Check the exact collection and namespace before registering any cursor.
    # A failed configuration cannot discard or advance a prior owner's state.
    switched = {"changed": False}
    try:
        semantic_index.check_namespace(store, uid, settings)
        collection = semantic_index.ensure_collection(settings)
        switched = semantic_index.ensure_fingerprint(store, uid, settings,
            fresh_collection_verified=collection.get("empty_verified") is True)
    except semantic_index.SemanticUnavailable as error:
        return {**semantic_index.status(store, user_id=uid, settings=settings), "ran": False,
                "reason": error.reason, "text_only": True, "switched": switched}
    try:
        limit = max(1, min(int(payload.get("messages", 200)), semantic_index.MAX_CHUNK_ROWS))
    except (TypeError, ValueError):
        limit = 200
    budget = max(10.0, min(float(payload.get("budget_seconds", INDEX_STEP_BUDGET_SECONDS)), 1800.0))
    deadline = time.monotonic() + budget
    drained = semantic_index.drain_queue(store, settings, user_id=uid, limit=limit, deadline=deadline)
    priority = store.user_search_settings_public(user_id=uid).get("priority_conversations") or []
    step = semantic_index.backfill_step(store, settings, user_id=uid, limit=limit,
                                        deadline=max(deadline, time.monotonic() + 1.0),
                                        priority_conversation_ids=priority)
    store._connection.commit()
    store.__dict__.pop('_search_coverage', None)
    scoped = semantic_index.status(store, user_id=uid, conversation_ids=priority, settings=settings) if priority else {}
    return {**semantic_index.status(store, user_id=uid, settings=settings),
            "ran": True, "reason": "", "drained": drained, "step": step,
            "priority": scoped, "switched": switched, "budget_seconds": budget}


def search_coverage(store: Any, *, user_id: str | None = None,
                    environment: dict[str, str] | None = None) -> dict[str, Any]:
    """Index readiness for the owner surface. Never raises, never leaks secrets."""
    from . import semantic_index

    uid = store._user(user_id)
    settings = semantic_index.resolve_settings(store, user_id=uid, environment=environment)
    coverage = text_coverage(store, user_id=uid)
    try:
        if settings.enabled:
            semantic_index.require_search_namespace(store, uid, settings)
            semantic = semantic_index.probe(settings)
        else:
            semantic = {'available': False, 'reason': 'not_configured'}
    except semantic_index.SemanticUnavailable as error:
        semantic = {'available': False, 'reason': error.reason}
    vector = semantic_index.status(store, user_id=uid, settings=settings) if settings.enabled else {}
    priority = store.user_search_settings_public(user_id=uid).get('priority_conversations') or []
    scoped = semantic_index.status(store, user_id=uid, conversation_ids=priority, settings=settings) if priority else {}
    return {
        'text': coverage,
        'semantic': {**semantic,
                     'enabled': settings.enabled, 'collection': settings.qdrant_collection,
                     'model': settings.embedding_model, **vector},
        # A scoped slice is reported next to the global numbers so a partial
        # index is never presented as full coverage of the whole history.
        'scope': {'conversation_ids': priority, **(scoped or {})},
        'text_only': not bool(semantic.get('available')),
    }


def _conversation_context(
    store: Any, user_id: str, conversation_ids: Sequence[str]
) -> tuple[dict[str, dict[str, Any]], dict[str, int]]:
    """Load latest message and unread count for many chats in two queries."""
    ids = [str(value) for value in conversation_ids if str(value)]
    if not ids:
        return {}, {}
    placeholders = ",".join("?" for _ in ids)
    with store._read_connection() as db:
        # Seek the end of each chat's time index instead of ranking all its messages.
        chat_values = ",".join("(?)" for _ in ids)
        latest_rows = db.execute(
            f"WITH chats(id) AS (VALUES {chat_values}) "
            "SELECT m.conversation_id,m.message_id,m.body,m.received_at "
            "FROM chats JOIN messages m ON m.rowid=("
            " SELECT rowid FROM messages WHERE user_id=? AND conversation_id=chats.id "
            " AND deleted_at IS NULL ORDER BY received_at DESC,rowid DESC LIMIT 1)",
            [*ids, user_id],
        ).fetchall()
        unread_rows = db.execute(
            "SELECT conversation_id,COUNT(*) AS unread_count FROM messages "
            "WHERE user_id=? AND deleted_at IS NULL AND seen_at IS NULL "
            f"AND conversation_id IN ({placeholders}) GROUP BY conversation_id",
            [user_id, *ids],
        ).fetchall()
    latest = {str(row["conversation_id"]): dict(row) for row in latest_rows}
    unread = {str(row["conversation_id"]): int(row["unread_count"]) for row in unread_rows}
    return latest, unread


def _found_cte_prefix(sqlite_version: tuple[int, int, int]) -> str:
    # SQLite 3.35 added the planner hint; older runtimes use a plain CTE.
    return "WITH found AS MATERIALIZED (" if sqlite_version >= (3, 35, 0) else "WITH found AS ("


def search_conversations(store: Any, query: str, *, source: str|None=None, account_ref: str|None=None,
                         limit: int=100, user_id: str|None=None,
                         match_type: str='all', offset: int=0, conversation_ids: Sequence[str]=(),
                         excluded_chats=(), chat_grants=None) -> list[dict[str,object]]:
    """Conversation-collapsed search for the chat list. Message-level callers use
    :func:`search_messages`, which has no scan ceiling and no conversation grouping."""
    text=normalize(query)[:256]; tokens=text.split()
    if not tokens or len(text)<2:
        return []
    uid=store._user(user_id); limit=max(1,min(int(limit),500)); offset=max(0,int(offset))
    where=['d.user_id=?','c.user_id=?',"NOT EXISTS (SELECT 1 FROM phone_conversation_aliases a WHERE a.user_id=c.user_id AND a.old_id=c.id)"]
    args: list[object]=[uid,uid]
    if source:
        if source in {'mail','email','gmail'}:
            where.append("(c.source IN ('mail','email','gmail') OR c.source LIKE 'gmail:%' OR c.source LIKE 'email:%')")
        elif source=='matrix': where.append("(c.source='matrix' OR c.source LIKE 'matrix:%')")
        else: where.append('c.source=?'); args.append(source)
    if account_ref: where.append('c.account_ref=?'); args.append(account_ref)
    _apply_chat_scope(where, args, conversation_ids=conversation_ids,
                      excluded_chats=excluded_chats, chat_grants=chat_grants)
    base='''SELECT d.*,c.source,c.sender,c.identity_id,c.account_ref,c.updated_at,
      m.message_id,m.body,m.received_at,
      COALESCE(NULLIF((SELECT name FROM contact_names x WHERE x.user_id=c.user_id
        AND x.source=c.source AND x.sender=c.sender AND x.is_explicit=1),''),
        NULLIF(trim(COALESCE(p.first_name,'')||' '||COALESCE(p.last_name,'')),''),
        NULLIF('@'||p.username,'@'),NULLIF(p.phone,''),
        (SELECT name FROM contact_names n WHERE n.user_id=c.user_id AND n.source=c.source AND n.sender=
        CASE WHEN c.source IN ('max','phone','vk','yandex') AND c.account_ref!='' AND c.peer_id!='' THEN 'chat:'||c.account_ref||':'||c.peer_id ELSE c.sender END)) AS display_name
      FROM search_documents d JOIN conversations c ON c.id=d.conversation_id AND c.user_id=d.user_id
      LEFT JOIN messages m ON m.rowid=d.message_rowid
      LEFT JOIN search_profiles p ON p.user_id=c.user_id AND p.conversation_id=c.id'''
    evaluator = store_read_evaluator(store)
    exact_match, fuzzy_match = _fts_terms(tokens, evaluator=evaluator)
    found, found_args = _exact_document_ids(
        tokens, exact_match, uid, store.capability_enabled('download', user_id=uid)
    )
    with store._lock:
        # Share the FTS query between page selection and winner recovery.
        # Force reuse of the hits when the SQLite runtime supports the hint.
        # Contact hits have priority; otherwise the newest hit wins, with the
        # document ID breaking timestamp ties just as in message search.
        exact = store._connection.execute(
            _found_cte_prefix(sqlite3.sqlite_version_info) + found + "),"
            " page AS (SELECT c.id AS conversation_id,c.user_id,"
            " MAX(d.kind='contact') AS priority,MAX(m.received_at) AS latest"
            " FROM found CROSS JOIN search_documents d ON d.id=found.id"
            " CROSS JOIN conversations c ON d.conversation_id=c.id AND d.user_id=c.user_id"
            " LEFT JOIN messages m ON m.rowid=d.message_rowid WHERE " + " AND ".join(where)
            + " GROUP BY c.id"
            " ORDER BY priority DESC,CASE WHEN MAX(d.kind='contact')=1 THEN MAX(c.updated_at)"
            " ELSE MAX(m.received_at) END DESC,c.id LIMIT ? OFFSET ?),"
            " winners AS (SELECT CASE WHEN priority=1 THEN ("
            " SELECT id FROM search_documents WHERE user_id=page.user_id"
            " AND conversation_id=page.conversation_id AND kind='contact') ELSE ("
            " SELECT MAX(t.id) FROM search_documents t LEFT JOIN messages x ON x.rowid=t.message_rowid"
            " WHERE t.user_id=page.user_id AND t.conversation_id=page.conversation_id"
            " AND t.kind='message' AND x.received_at IS page.latest"
            # Keep the tie lookup on the chat index, not a walk of every hit per chat.
            " AND +t.id IN (SELECT id FROM found)) END AS id FROM page) "
            + base + " WHERE d.id IN (SELECT id FROM winners) ORDER BY (d.kind='contact') DESC,"
            " CASE WHEN d.kind='contact' THEN c.updated_at ELSE m.received_at END DESC,d.conversation_id",
            [*found_args, *args, limit if match_type != 'fuzzy' else 100000,
             offset if match_type != 'fuzzy' else 0],
        ).fetchall()
        selected=[(dict(r),'exact') for r in exact] if match_type!='fuzzy' else []
        if match_type!='exact' and (match_type == 'fuzzy' or len(exact) < limit):
            # Keep all contacts. Rank message typos within the authorized scope
            # and bound the candidate set before fetching full rows.
            deadline = time.monotonic() + FUZZY_SECONDS
            contact_rows = _rows_until(
                deadline,
                store._connection,
                base + ' WHERE ' + ' AND '.join(where)
                + " AND d.kind='contact' ORDER BY m.received_at DESC",
                args,
            )
            if fuzzy_match:
                ranked_ids = [
                    int(row[0]) for row in _rows_until(
                        deadline,
                        store._connection,
                        "SELECT d.rowid FROM search_fts f "
                        "CROSS JOIN search_documents d ON d.rowid=f.rowid "
                        "JOIN conversations c ON c.id=d.conversation_id AND c.user_id=d.user_id "
                        "WHERE search_fts MATCH ? AND " + " AND ".join(where) +
                        " AND d.kind='message' ORDER BY rank LIMIT 5000",
                        [fuzzy_match, *args],
                    )
                ]
                placeholders = ",".join("?" for _ in ranked_ids)
                message_pages = [_rows_until(
                    deadline,
                    store._connection,
                    base + ' WHERE ' + ' AND '.join(where)
                    + " AND d.kind='message' AND d.id IN (" + placeholders + ")",
                    [*args, *ranked_ids],
                )] if ranked_ids else []
            else:
                # Words too short for the trigram index are looked for in the newest messages, page
                # by page: the caller holds the store lock, and incoming messages wait for it.
                newest = (base + ' WHERE ' + ' AND '.join(where).replace('d.user_id=?', '+d.user_id=?')
                          + " AND d.kind='message' AND d.id<? ORDER BY d.id DESC LIMIT ?")
                message_pages = _newest_pages(
                    lambda before: _rows_until(deadline, store._connection, newest, [*args, before, FUZZY_PAGE]),
                    FUZZY_PAGE)
            near = lru_cache(maxsize=32768)(_distance)
            native_score = _selected_query_native_fuzzy_score(evaluator)
            found: dict[str, tuple[tuple[int, int, float], dict[str, Any]]] = {}
            exact_ids = {str(r['conversation_id']) for r in exact}
            for page in chain([contact_rows], message_pages):
                if not _rank_page(
                    page, found, exact_ids,
                    score=lambda text: _fuzzy_score(
                        tokens, text, text.split(), evaluator=evaluator, near=near,
                        native_score=native_score,
                    ),
                    expired=lambda: time.monotonic() >= deadline,
                ):
                    break
            fuzzy=[(r,'fuzzy') for _,r in sorted(found.values(),key=lambda x:x[0])]
            selected+=fuzzy[offset:offset+limit] if match_type=='fuzzy' else fuzzy[:max(0,limit-len(selected))]
        results=[]
        latest_by_chat, unread_by_chat = _conversation_context(
            store, uid, [str(row['conversation_id']) for row, _ in selected]
        )
        for r,kind in selected:
            cid=r['conversation_id']
            latest=latest_by_chat.get(str(cid))
            unread=unread_by_chat.get(str(cid), 0)
            message=r if r['kind']=='message' else (dict(latest) if latest else {})
            results.append({'id':cid,'source':r['source'],'sender':r['sender'],'identity_id':r['identity_id'],
              'display_name':r['display_name'],'account_ref':r['account_ref'],'preview':str(message.get('body') or '')[:300],
              'unread_count':unread,'last_at':message.get('received_at') or r['updated_at'],
              'match_message_id':message.get('message_id') or '', 'match_body':str(message.get('body') or '')[:500],
              'match_type':kind,'match_field':'contact' if r['kind']=='contact' else 'message'})
        return results


CONVERSATION_LOOKUP_SELECT = '''SELECT c.id AS conversation_id,c.source,c.sender,c.identity_id,
  c.account_ref,c.updated_at,m.message_id,m.body,m.received_at,
  COALESCE(NULLIF((SELECT name FROM contact_names x WHERE x.user_id=c.user_id
    AND x.source=c.source AND x.sender=c.sender AND x.is_explicit=1),''),
    NULLIF(trim(COALESCE(p.first_name,'')||' '||COALESCE(p.last_name,'')),''),
    NULLIF('@'||p.username,'@'),NULLIF(p.phone,''),
    (SELECT name FROM contact_names n WHERE n.user_id=c.user_id AND n.source=c.source AND n.sender=
      CASE WHEN c.source IN ('max','phone','vk','yandex') AND c.account_ref!='' AND c.peer_id!=''
      THEN 'chat:'||c.account_ref||':'||c.peer_id ELSE c.sender END)) AS display_name
  FROM conversations c
  LEFT JOIN messages m ON m.rowid=(SELECT rowid FROM messages WHERE user_id=c.user_id
    AND conversation_id=c.id AND deleted_at IS NULL ORDER BY received_at DESC,rowid DESC LIMIT 1)
  LEFT JOIN search_profiles p ON p.user_id=c.user_id AND p.conversation_id=c.id
  WHERE c.user_id=? AND c.id=?'''


MESSAGE_LOOKUP_SELECT = '''SELECT m.message_id,m.body,m.received_at,m.direction,m.provider_thread_id,
  m.provider_reply_to,c.id AS conversation_id,c.source,c.sender,c.account_ref,c.peer_id,
  c.conversation_kind,'' AS sender_name,COALESCE(p.username,'') AS peer_username,
  COALESCE(NULLIF((SELECT name FROM contact_names x WHERE x.user_id=c.user_id
    AND x.source=c.source AND x.sender=c.sender AND x.is_explicit=1),''),
    NULLIF(trim(COALESCE(p.first_name,'')||' '||COALESCE(p.last_name,'')),''),
    NULLIF('@'||p.username,'@'),NULLIF(p.phone,''),NULLIF(n.name,''),'') AS display_name
  FROM messages m
  JOIN conversations c ON c.id=m.conversation_id AND c.user_id=m.user_id
  LEFT JOIN search_profiles p ON p.user_id=c.user_id AND p.conversation_id=c.id
  LEFT JOIN contact_names n ON n.user_id=c.user_id AND n.source=c.source AND n.sender=
    CASE WHEN c.source IN ('max','phone','vk','yandex') AND c.account_ref!='' AND c.peer_id!=''
    THEN 'chat:'||c.account_ref||':'||c.peer_id ELSE c.sender END
  WHERE m.user_id=? AND m.message_id=? AND m.deleted_at IS NULL'''


def lookup_conversation(store: Any, conversation_id: str, *, user_id: str | None = None,
                         source: str | None = None, account_ref: str | None = None,
                         excluded_chats=(), chat_grants=None) -> dict[str, Any] | None:
    """Exact conversation lookup by id, in the same row shape as a search hit.

    The search index only holds text, so an identifier is resolved against the
    live conversations table instead: a chat that was never indexed is still
    found by its id.
    """
    uid = store._user(user_id)
    conversation_id = store.resolve_conversation_id(str(conversation_id), user_id=uid)
    args: list[object] = [uid, conversation_id]
    clause = ''
    if source:
        clause = ' AND ' + source_clause(source)
        if source_clause(source) == 'c.source=?':
            args.append(source)
    if account_ref:
        clause += ' AND c.account_ref=?'
        args.append(account_ref)
    for predicate, bindings in _chat_conditions(excluded_chats=excluded_chats, chat_grants=chat_grants):
        if predicate:
            clause += " AND " + predicate
            args.extend(bindings)
    with store._read_connection() as db:
        row = db.execute(
            CONVERSATION_LOOKUP_SELECT + clause, args).fetchone()
        if row is None:
            return None
        unread = db.execute(
            'SELECT COUNT(*) FROM messages WHERE user_id=? AND conversation_id=?'
            ' AND seen_at IS NULL AND deleted_at IS NULL', (uid, conversation_id)).fetchone()[0]
    r = dict(row)
    return {'id': str(r['conversation_id']), 'source': r['source'], 'sender': r['sender'],
      'identity_id': r['identity_id'], 'display_name': r['display_name'],
      'account_ref': r['account_ref'], 'preview': str(r['body'] or '')[:300],
      'unread_count': int(unread), 'last_at': r['received_at'] or r['updated_at'],
      'match_message_id': r['message_id'] or '', 'match_body': str(r['body'] or '')[:500],
      'match_type': 'exact', 'match_field': 'id'}


def lookup_message(store: Any, message_id: str, *, source: str | None = None,
                   account_ref: str | None = None, user_id: str | None = None,
                   base_url: str = '', conversation_ids: Sequence[str] = (),
                   excluded_chats=(), chat_grants=None) -> dict[str, Any] | None:
    """Exact message lookup by id, in the same row shape as a search hit."""
    uid = store._user(user_id)
    args: list[object] = [uid, str(message_id)]
    clause = ''
    if source:
        clause = ' AND ' + source_clause(source)
        if source_clause(source) == 'c.source=?':
            args.append(source)
    if account_ref:
        clause += ' AND c.account_ref=?'
        args.append(account_ref)
    for predicate, bindings in _chat_conditions(conversation_ids=conversation_ids, excluded_chats=excluded_chats, chat_grants=chat_grants):
        if predicate:
            clause += " AND " + predicate
            args.extend(bindings)
    with store._lock:
        rows = store._connection.execute(
            MESSAGE_LOOKUP_SELECT + clause + ' ORDER BY m.received_at DESC', args).fetchall()
    if not rows:
        return None
    if len(rows) > 1:
        raise ValueError('message_id is ambiguous; provide channel')
    return _hit(store, uid, dict(rows[0]), kind='exact', score=1.0, base_url=base_url)
