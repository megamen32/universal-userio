"""Conservative workspace migration subset against actual legacy decisions.

Executes only the existing migration on fictional in-memory rows and the exact
new fixed SQL fragments. No provider, real conversation, grant or marker write
by the partial stage. Native Rust admission/transaction tests are separate.
"""
import ast
import itertools
import re
import sqlite3
from collections import defaultdict
from pathlib import Path
from types import SimpleNamespace

ROOT = Path(__file__).resolve().parents[1]
SOURCE = (ROOT / "rust/userio-read-store/src/workspace_policy_negative_migration.rs").read_text()


def fixed(name):
    value, = re.findall(rf'const {name}: &str\s*=\s*"([^"]+)";', SOURCE, re.S)
    return value


def legacy_migration():
    tree = ast.parse((ROOT / "src/universal_userio/store.py").read_text())
    method, = [node for node in ast.walk(tree) if isinstance(node, ast.FunctionDef)
               and node.name == "_workspace_policy_migration"]
    namespace = {"time": SimpleNamespace(time=lambda: 10.0)}
    exec(compile(ast.Module(body=[method], type_ignores=[]),
                 "<legacy workspace policy migration>", "exec"), namespace)
    return namespace[method.name]


MOVABLE_OCCUPANT = [
    ("fixture-owner", "dup-a", "legacy-a", "telegram", "fixture-account", "42", "direct"),
    ("fixture-owner", "dup-b", "legacy-b", "telegram", "fixture-account", "42", "unknown"),
    # This row may move before the duplicate key is processed. The partial
    # stage must not infer that it remains an occupied outsider.
    ("fixture-owner", "movable", "telegram:fixture-account:42", "telegram", "fixture-account", "100", "direct"),
    ("fixture-owner", "singleton", "legacy-s", "telegram", "fixture-account", "55", "direct"),
]
FIXED = [
    ("fixture-owner", "occupant", "telegram:fixture-account:55", "sms", "", "", "direct"),
    ("fixture-other", "dup-a", "legacy-a", "telegram", "fixture-account", "42", "direct"),
    ("fixture-owner", "other-account", "legacy-c", "telegram", "other-account", "42", "direct"),
    ("fixture-owner", "malformed", "legacy-m", "telegram", "fixture-account", "4x", "direct"),
    # Noncanonical --42 passes Python lstrip('-').isdigit(), but the
    # conservative native subset defers both rather than invent a key.
    ("fixture-owner", "malformed-legacy-a", "legacy-ma", "telegram", "fixture-account", "--42", "direct"),
    ("fixture-owner", "malformed-legacy-b", "legacy-mb", "telegram", "fixture-account", "--42", "direct"),
    ("fixture-owner", "missing-account", "legacy-n", "telegram", "", "42", "direct"),
    ("fixture-owner", "stable-group", "legacy-g", "whatsapp", "", "", "group"),
    ("fixture-owner", "stable-channel", "legacy-h", "telegram", "", "", "channel"),
    ("fixture-owner", "stable-bot", "legacy-i", "telegram", "", "", "telegram_bot"),
    ("fixture-owner", "pending-unknown", "legacy-u", "email", "", "", "unknown"),
]


def fixture(rows):
    db = sqlite3.connect(":memory:")
    db.row_factory = sqlite3.Row
    db.executescript("""
      CREATE TABLE settings(key TEXT PRIMARY KEY,value TEXT NOT NULL);
      CREATE TABLE conversations(
          user_id TEXT NOT NULL,id TEXT NOT NULL,conversation_key TEXT NOT NULL,
          source TEXT NOT NULL,account_ref TEXT NOT NULL DEFAULT '',
          peer_id TEXT NOT NULL DEFAULT '',conversation_kind TEXT NOT NULL DEFAULT 'unknown',
          sender TEXT NOT NULL DEFAULT 'fictional',
          PRIMARY KEY(user_id,id),UNIQUE(user_id,conversation_key));
      CREATE TABLE messages(user_id TEXT,conversation_id TEXT,source TEXT,message_id TEXT,received_at REAL);
      CREATE TABLE workspace_exclusions(user_id TEXT NOT NULL,conversation_id TEXT NOT NULL,
          source TEXT NOT NULL,reason TEXT NOT NULL DEFAULT '',created_at REAL NOT NULL,updated_at REAL NOT NULL,
          PRIMARY KEY(user_id,conversation_id));
      CREATE TABLE workspace_chat_rules(user_id TEXT NOT NULL,conversation_id TEXT NOT NULL,
          action TEXT NOT NULL,reason TEXT NOT NULL DEFAULT '',created_at REAL NOT NULL,updated_at REAL NOT NULL,
          PRIMARY KEY(user_id,conversation_id));
      CREATE TABLE workspace_policy_defaults(user_id TEXT NOT NULL,conversation_kind TEXT NOT NULL,
          enabled INTEGER NOT NULL,updated_at REAL NOT NULL,PRIMARY KEY(user_id,conversation_kind));
      CREATE TABLE workspace_events(seq INTEGER PRIMARY KEY AUTOINCREMENT,user_id TEXT NOT NULL,
          source TEXT NOT NULL,message_id TEXT NOT NULL,conversation_id TEXT NOT NULL,
          eligible INTEGER NOT NULL DEFAULT 0,reconciled INTEGER NOT NULL DEFAULT 0,
          UNIQUE(user_id,source,message_id));
    """)
    for owner, cid, key, source, account, peer, kind in rows:
        db.execute("""INSERT INTO conversations(user_id,id,conversation_key,source,account_ref,peer_id,conversation_kind)
                   VALUES(?,?,?,?,?,?,?)""", (owner, cid, key, source, account, peer, kind))
        db.execute("""INSERT INTO workspace_events(user_id,source,message_id,conversation_id,eligible)
                   VALUES(?,?,?,?,1)""", (owner, source, "fixture-event-" + cid, cid))
    db.execute("INSERT INTO workspace_chat_rules VALUES('fixture-owner','dup-a','allow','fixture rule',1,2)")
    db.execute("INSERT INTO workspace_exclusions VALUES('fixture-owner','dup-b','telegram','fixture old exclusion',3,4)")
    db.commit()
    return db


def table(db, name):
    return [tuple(row) for row in db.execute("SELECT * FROM " + name + " ORDER BY 1,2")]


def all_rows(db):
    return [table(db, table_name) for table_name in
            ("conversations", "workspace_events", "workspace_chat_rules", "workspace_exclusions", "settings")]


def negative_reference(db):
    if db.execute("SELECT 1 FROM settings WHERE key=?", (fixed("MARKER"),)).fetchone():
        return
    groups = defaultdict(list)
    for row in db.execute(fixed("SELECT_CANDIDATES")):
        owner, cid, account, peer, kind = tuple(row)
        digits = peer[1:] if peer.startswith("-") else peer
        if not account.strip() or not digits or not digits.isascii() or not digits.isdigit():
            continue
        groups[owner, account, peer].append((owner, cid, account, peer, kind))
    for group in groups.values():
        if len(group) < 2:
            continue
        for owner, cid, account, peer, kind in group:
            if kind != "unknown":
                assert db.execute(fixed("MARK_UNKNOWN"), (owner, cid, account, peer, kind)).rowcount == 1
            db.execute(fixed("INSERT_EXCLUSION"), (owner, cid, fixed("REASON"), 10.0))
            assert db.execute("SELECT 1 FROM workspace_exclusions WHERE user_id=? AND conversation_id=?",
                              (owner, cid)).fetchone()
            db.execute(fixed("ZERO_DUPLICATE_EVENTS"), (owner, cid))
    db.execute(fixed("ZERO_STABLE_NON_DIRECT_EVENTS"))


def test_proven_duplicate_subset_is_always_legacy_denied_across_rekey_orders():
    # A same-owner exact duplicate target always reaches the ambiguity
    # branch, but the unrelated occupied row can move first. Exercise every
    # initial order of those rows and a singleton with a conflicting key.
    for order in itertools.permutations(MOVABLE_OCCUPANT):
        expected, staged = fixture([*order, *FIXED]), fixture([*order, *FIXED])
        try:
            before = all_rows(staged)
            legacy_migration()(SimpleNamespace(_connection=expected))
            staged.execute("BEGIN")
            negative_reference(staged)
            legacy_exclusions = set(table(expected, "workspace_exclusions"))
            subset_exclusions = set(table(staged, "workspace_exclusions"))
            assert subset_exclusions <= legacy_exclusions
            assert {row[:2] for row in subset_exclusions} == {
                ("fixture-owner", "dup-a"), ("fixture-owner", "dup-b")
            }
            assert [(r[0], r[1], r[2]) for r in table(staged, "conversations")] == [
                (r[0], r[1], r[2]) for r in before[0]
            ]
            assert table(staged, "workspace_chat_rules") == before[2]
            assert table(staged, "settings") == []
            before_eligibility = {row[0]: row[5] for row in before[1]}
            legacy_eligibility = {row[0]: row[5] for row in table(expected, "workspace_events")}
            for row in table(staged, "workspace_events"):
                assert row[5] <= before_eligibility[row[0]]
                if row[5] != before_eligibility[row[0]]:
                    assert legacy_eligibility[row[0]] == 0
            unchanged = all_rows(staged)
            negative_reference(staged)
            assert all_rows(staged) == unchanged
            staged.rollback()
            assert all_rows(staged) == before
        finally:
            expected.close()
            staged.close()


def test_existing_legacy_marker_keeps_negative_stage_noop_and_no_new_marker():
    db = fixture([*MOVABLE_OCCUPANT, *FIXED])
    try:
        db.execute("INSERT INTO settings VALUES(?,'1')", (fixed("MARKER"),))
        db.commit()
        before = all_rows(db)
        db.execute("BEGIN")
        negative_reference(db)
        assert all_rows(db) == before
        db.rollback()
        assert all_rows(db) == before
        assert "SET conversation_key" not in SOURCE
        assert "SET eligible=1" not in SOURCE
        assert "INSERT OR IGNORE INTO main.settings" not in SOURCE
    finally:
        db.close()
