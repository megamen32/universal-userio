"""Fictional explicit historical metadata plan reference.

Execute only the existing pure/SQLite metadata branch on isolated in-memory
fixtures with already explicit peer/account metadata. No provider, caller
authority, events delivery or access; Rust must not reproduce legacy peer
guessing for malformed/untrusted rows. Fixture records the original SELECT
order and exact observed legacy metadata, not permission to change a row.
"""
import ast
import json
import sqlite3
from pathlib import Path
from types import SimpleNamespace

ROOT = Path(__file__).resolve().parents[1]
FIXTURE = ROOT / "rust/userio-core/tests/fixtures/historical_workspace_identity_plan.json"


def row(owner, cid, key, source, account, peer, kind="unknown", sender=None):
    return dict(owner=owner, id=cid, current_key=key, source=source,
                account_ref=account, peer_id=peer, kind=kind,
                sender=peer if sender is None else sender)


DUPLICATES = [
    row("fixture-owner", "dup-a", "legacy-a", "telegram", "fixture-account", "42", "direct"),
    row("fixture-owner", "dup-b", "legacy-b", "telegram", "fixture-account", "42"),
]
MOVABLE = row("fixture-owner", "movable", "telegram:fixture-account:42",
              "telegram", "fixture-account", "100")
SINGLETON_CONFLICTS = [
    row("fixture-owner", "singleton", "legacy-s", "telegram", "fixture-account", "55"),
    row("fixture-owner", "occupant", "telegram:fixture-account:55", "sms",
        "fixture-sms-account", "fixture-sms-peer", "direct"),
    row("fixture-owner", "other-account", "legacy-c", "telegram", "fixture-other-account", "42", "direct"),
    row("fixture-foreign", "dup-a", "legacy-a", "telegram", "fixture-account", "42"),
]
SCENARIOS = [
    ("occupied_duplicate_before_movable", [*DUPLICATES, MOVABLE, *SINGLETON_CONFLICTS]),
    ("movable_before_occupied_duplicate", [MOVABLE, *DUPLICATES, *SINGLETON_CONFLICTS]),
    ("singleton_swapping_occupied_keys", [
        row("fixture-owner", "fixture-first", "telegram:fixture-account:62",
            "telegram", "fixture-account", "61", "direct"),
        row("fixture-owner", "fixture-second", "telegram:fixture-account:61",
            "telegram", "fixture-account", "62", "direct"),
        row("fixture-owner", "fixture-free", "legacy-free",
            "telegram", "fixture-account", "63"),
        row("fixture-owner", "fixture-already-keyed", "telegram:fixture-account:64",
            "telegram", "fixture-account", "64", "group"),
    ]),
    ("explicit_metadata_classification", [
        row("fixture-owner", "fixture-positive", "legacy-positive", "telegram", "fixture-account", "0071"),
        row("fixture-owner", "fixture-negative", "legacy-negative", "telegram", "fixture-account", "-71"),
        row("fixture-owner", "fixture-mail", "legacy-mail", "email", "fixture-mail-account", "fixture-peer"),
        row("fixture-owner", "fixture-gmail", "legacy-gmail", "gmail:fixture", "fixture-mail-account", "fixture-peer"),
        row("fixture-owner", "fixture-chatgpt", "legacy-chatgpt", "CHATGPT:fixture", "fixture-chat-account", "fixture-peer"),
        row("fixture-owner", "fixture-max", "legacy-max", "max", "fixture-max-account", "fixture-peer"),
        row("fixture-owner", "fixture-whatsapp-group", "legacy-wa-g", "whatsapp", "fixture-wa-account", "fixture-group@g.us"),
        row("fixture-owner", "fixture-whatsapp-direct", "legacy-wa-d", "whatsapp", "fixture-wa-account", "fixture-direct@s.whatsapp.net"),
        row("fixture-owner", "fixture-whatsapp-lid", "legacy-wa-l", "whatsapp", "fixture-wa-account", "fixture-direct@lid"),
        row("fixture-owner", "fixture-vk-unknown", "legacy-v", "vk", "fixture-vk-account", "fixture-peer"),
        row("fixture-owner", "fixture-existing-channel", "legacy-existing", "email", "fixture-mail-account", "fixture-peer", "channel"),
    ]),
]


def legacy_method():
    source = (ROOT / "src/universal_userio/store.py").read_text()
    function, = [node for node in ast.walk(ast.parse(source))
                 if isinstance(node, ast.FunctionDef) and node.name == "_workspace_policy_migration"]
    namespace = {"time": SimpleNamespace(time=lambda: 10.0)}
    exec(compile(ast.Module(body=[function], type_ignores=[]),
                 "<legacy historical workspace metadata>", "exec"), namespace)
    return namespace[function.name]


def fixture(rows):
    db = sqlite3.connect(":memory:")
    db.row_factory = sqlite3.Row
    db.executescript("""
      CREATE TABLE settings(key TEXT PRIMARY KEY,value TEXT NOT NULL);
      CREATE TABLE conversations(
          user_id TEXT NOT NULL,id TEXT NOT NULL,conversation_key TEXT NOT NULL,
          source TEXT NOT NULL,account_ref TEXT NOT NULL DEFAULT '',
          peer_id TEXT NOT NULL DEFAULT '',sender TEXT NOT NULL,
          conversation_kind TEXT NOT NULL DEFAULT 'unknown',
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
    for item in rows:
        db.execute("""INSERT INTO conversations(user_id,id,conversation_key,source,account_ref,peer_id,sender,conversation_kind)
                   VALUES(:owner,:id,:current_key,:source,:account_ref,:peer_id,:sender,:kind)""", item)
        # Existing rules are not prerequisites for metadata planning and
        # must remain intact regardless of the eventual ambiguity outcome.
        db.execute("INSERT INTO workspace_chat_rules VALUES(?,?, 'inherit','fixture-rule',1,2)",
                   (item["owner"], item["id"]))
    db.commit()
    return db


def reference():
    cases = []
    migrate = legacy_method()
    for name, rows in SCENARIOS:
        db = fixture(rows)
        try:
            actual_order = list(db.execute("""SELECT user_id,id,account_ref,peer_id,conversation_key
                FROM conversations WHERE source='telegram' AND account_ref!='' AND peer_id!=''"""))
            rules = [tuple(r) for r in db.execute("SELECT * FROM workspace_chat_rules ORDER BY user_id,conversation_id")]
            migrate(SimpleNamespace(_connection=db))
            assert [tuple(r) for r in db.execute(
                "SELECT * FROM workspace_chat_rules ORDER BY user_id,conversation_id")] == rules
            assert db.execute("SELECT COUNT(*) FROM conversations").fetchone()[0] == len(rows)
            for owner in sorted({item["owner"] for item in rows}):
                own = [item for item in rows if item["owner"] == owner]
                expected = []
                for item in own:
                    result = db.execute("""SELECT conversation_key,conversation_kind FROM conversations
                                         WHERE user_id=? AND id=?""", (owner, item["id"])).fetchone()
                    excluded = db.execute("""SELECT 1 FROM workspace_exclusions
                        WHERE user_id=? AND conversation_id=?""", (owner, item["id"])).fetchone() is not None
                    expected.append(dict(id=item["id"], proposed_key=result["conversation_key"],
                                         proposed_kind=result["conversation_kind"],
                                         legacy_ambiguity_observed=excluded))
                cases.append(dict(name=name + ":" + owner, owner=owner, rows=own,
                                  observed_telegram_order=[r["id"] for r in actual_order if r["user_id"] == owner],
                                  expected=expected))
        finally:
            db.close()
    return cases


def render(cases):
    lines = ["["]
    for index, case in enumerate(cases):
        lines += ["  {", "    \"name\": " + json.dumps(case["name"]) + ",",
                  "    \"owner\": " + json.dumps(case["owner"]) + ",", "    \"rows\": ["]
        for i, item in enumerate(case["rows"]):
            lines.append("      " + json.dumps(item, separators=(",", ":")) + ("," if i + 1 < len(case["rows"]) else ""))
        lines += ["    ],", "    \"observed_telegram_order\": " + json.dumps(case["observed_telegram_order"]) + ",",
                  "    \"expected\": ["]
        for i, item in enumerate(case["expected"]):
            lines.append("      " + json.dumps(item, separators=(",", ":")) + ("," if i + 1 < len(case["expected"]) else ""))
        lines += ["    ]", "  }" + ("," if index + 1 < len(cases) else "")]
    return "\n".join(lines + ["]", ""])


def test_historical_metadata_plan_fixture_matches_actual_legacy_explicit_rows():
    assert json.loads(FIXTURE.read_text()) == reference()
