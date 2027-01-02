"""Independent legacy eligibility query and new exact owner-scoped metadata SQL."""
import ast
import re
import sqlite3
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]


def test_owner_scope_projects_only_the_legacy_ordered_connector_categories():
    tree = ast.parse((ROOT / "src/universal_userio/account_connections.py").read_text())
    poller = next(n for n in tree.body if isinstance(n, ast.ClassDef) and n.name == "UserAccountPoller")
    run = next(n for n in poller.body if isinstance(n, ast.FunctionDef) and n.name == "run")
    legacy = next(n.value for n in ast.walk(run) if isinstance(n, ast.Constant)
                  and isinstance(n.value, str) and "FROM provider_accounts WHERE enabled=1" in n.value)
    # Fictional public metadata only; connector reference values are inert
    # fixture category markers. The new SQL never projects that column.
    db = sqlite3.connect(":memory:")
    db.execute("CREATE TABLE provider_accounts(user_id TEXT,id TEXT,provider TEXT,can_read INTEGER,enabled INTEGER,credential_ref TEXT)")
    rows = [("fixture","x-"+provider,provider,1,1,"connector:fixture")
            for provider in ("matrix","email","vk","max","yandex","dion","gmail","sms")]
    rows += [("fixture","disabled","matrix",1,0,"connector:fixture"),
             ("fixture","local","matrix",1,1,"env:fixture"),
             ("other","foreign","matrix",1,1,"connector:fixture"),
             ("fixture","no-read","email",0,1,"connector:fixture")]
    db.executemany("INSERT INTO provider_accounts VALUES(?,?,?,?,?,?)",rows)
    expected = [(uid, account, provider, next(row[3] for row in rows if row[:3]==(uid,account,provider)),1)
                for uid,account,provider,_ in db.execute(legacy) if uid=="fixture"]
    source = (ROOT / "rust/userio-read-store/src/configured_connected_poll_source.rs").read_text()
    sql = re.search(r'const CONNECTED_POLL_QUERY: &str = "(.*?)";', source, re.S).group(1)
    actual = db.execute(sql,("fixture",))
    assert tuple(column[0] for column in actual.description)==("user_id","id","provider","can_read","enabled")
    assert actual.fetchall()==expected
    assert len(expected)==7
    db.close()
