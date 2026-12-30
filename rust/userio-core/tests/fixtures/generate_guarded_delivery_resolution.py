"""Regenerate reviewed guard fixtures using exact Python Store SQL methods.

Only synthetic in-memory SQLite. No UserIO service/module import, provider, or
real data. Source methods are extracted unchanged via AST; fixed clock.
Run from repository root with Python 3.10+.
"""
import ast
import json
import sqlite3
import threading
from pathlib import Path
from types import SimpleNamespace

ROOT = Path(__file__).resolve().parents[4]
SOURCE = ROOT / "src/universal_userio/store.py"
OUT = Path(__file__).with_name("guarded_delivery_resolution_v1.json")

def baseline():
    tree = ast.parse(SOURCE.read_text())
    names = {"approve_reconciled_delivery", "release_reconciled_delivery"}
    cls = next(node for node in tree.body if isinstance(node, ast.ClassDef)
               and names <= {n.name for n in node.body if isinstance(n, ast.FunctionDef)})
    methods = [n for n in cls.body if isinstance(n, ast.FunctionDef) and n.name in names]
    env = {"time": SimpleNamespace(time=lambda: 100.0)}
    exec(compile(ast.Module(body=methods,type_ignores=[]),str(SOURCE),"exec"),env)
    class Fixture:
        approve_reconciled_delivery = env["approve_reconciled_delivery"]
        release_reconciled_delivery = env["release_reconciled_delivery"]
        def _user(self, owner):
            return owner
    return Fixture

def case(name, **changes):
    values = dict(id=name, status="sending", generation=3, expected_generation=3,
                  expected_lease_owner=None, lease_worker=None, lease_until=None,
                  expected_text=None, expected_conversation=None,
                  competing=False, scheduled=False, outcome="delivered")
    values.update(changes)
    return values

def run(Fixture, values):
    f = Fixture()
    f._lock = threading.RLock()
    db = f._connection = sqlite3.connect(":memory:")
    db.row_factory = sqlite3.Row
    db.executescript("""
      CREATE TABLE drafts(user_id TEXT,id TEXT,status TEXT,outbox_receipt TEXT,
        delivery_attempt_generation INTEGER,body TEXT,conversation_id TEXT,approved_at REAL,
        sending_at REAL,delivery_state TEXT,schedule_date REAL,delivery_next_check_at REAL,
        delivery_reason TEXT,PRIMARY KEY(user_id,id));
      CREATE TABLE draft_delivery_reconciliation_leases(user_id TEXT,draft_id TEXT,
        worker_id TEXT,lease_until REAL,PRIMARY KEY(user_id,draft_id));
    """)
    row = ("owner-a","draft","sending","prior",3,"fixture body","chat",None,90.,
           "claimed",None,105.,"prior")
    with db:
        target = list(row)
        target[2] = values["status"]
        target[4] = values["generation"]
        target[10] = 120. if values["scheduled"] else None
        db.execute("INSERT INTO drafts VALUES (?,?,?,?,?,?,?,?,?,?,?,?,?)", target)
        foreign = list(row)
        foreign[0] = "owner-b"
        db.execute("INSERT INTO drafts VALUES (?,?,?,?,?,?,?,?,?,?,?,?,?)", foreign)
        if values["competing"]:
            sibling = list(row)
            sibling[1] = "other-draft"
            sibling[5] = "different fixture text"
            db.execute("INSERT INTO drafts VALUES (?,?,?,?,?,?,?,?,?,?,?,?,?)", sibling)
        if values["lease_worker"] is not None:
            db.execute("INSERT INTO draft_delivery_reconciliation_leases VALUES (?,?,?,?)",
                       ("owner-a","draft",values["lease_worker"],values["lease_until"]))
    shared = dict(user_id="owner-a",expected_generation=values["expected_generation"],
                  expected_lease_owner=values["expected_lease_owner"])
    if values["outcome"] == "delivered":
        result=f.approve_reconciled_delivery("draft","fixture-receipt",**shared,
          expected_text=values["expected_text"],expected_conversation_id=values["expected_conversation"])
    else:
        result=f.release_reconciled_delivery("draft",**shared,reason="proof-none")
    final=dict(db.execute("SELECT status,outbox_receipt,delivery_attempt_generation,approved_at,sending_at,"
        "delivery_state,delivery_next_check_at,delivery_reason FROM drafts WHERE user_id='owner-a' AND id='draft'").fetchone())
    assert tuple(db.execute("SELECT * FROM drafts WHERE user_id='owner-b'").fetchone()) == tuple(foreign)
    db.close()
    return {**values,"expected":{"applied":result["applied"],**final}}

def main():
    cases = [
        case("approve"),
        case("scheduled",scheduled=True),
        case("late-unknown",status="delivery_unknown"),
        case("stale-generation",expected_generation=2),
        case("terminal-approved",status="approved"),
        case("terminal-proposed",status="proposed"),
        case("lease-current",expected_lease_owner="worker",lease_worker="worker",lease_until=101.),
        case("lease-expired",expected_lease_owner="worker",lease_worker="worker",lease_until=100.),
        case("lease-replaced",expected_lease_owner="worker",lease_worker="other",lease_until=101.),
        case("lease-missing",expected_lease_owner="worker"),
        case("payload-exact",expected_text="fixture body",expected_conversation="chat"),
        case("payload-text-changed",expected_text="other"),
        case("payload-chat-changed",expected_conversation="other"),
        case("competing-different",expected_text="fixture body",competing=True),
        case("native-receipt-no-text",competing=True),
        case("release",outcome="not_submitted"),
        case("release-late-unknown",outcome="not_submitted",status="delivery_unknown"),
        case("release-stale",outcome="not_submitted",expected_generation=2),
        case("release-terminal",outcome="not_submitted",status="approved"),
        case("release-expired-lease",outcome="not_submitted",expected_lease_owner="worker",lease_worker="worker",lease_until=100.),
        case("release-current-lease",outcome="not_submitted",expected_lease_owner="worker",lease_worker="worker",lease_until=101.),
    ]
    rows=[run(baseline(),row) for row in cases]
    OUT.write_text(json.dumps(rows,ensure_ascii=False,indent=2)+"\n")
    print(f"{len(rows)} exact Python guarded SQL fixture cases generated")

if __name__=="__main__":
    main()
