"""Read the actual Rust query and exact legacy bootstrap success predicate."""
from pathlib import Path
import re
import sqlite3
import pytest

ROOT=Path(__file__).resolve().parents[1]
RUST=ROOT/"rust/userio-read-store/src"
STORE=ROOT/"src/universal_userio/store.py"

def query():
    source=(RUST/"earliest_owner_bootstrap_observation.rs").read_text()
    return re.search(r'const EARLIEST_CONFIGURED_QUERY: &str = r#"(.*?)"#;', source, re.S).group(1)

def legacy_query():
    source=STORE.read_text().split("def _bootstrap_owner(self)",1)[1]
    return re.search(r'"""(SELECT 1 FROM settings s JOIN users u ON u.id=s.value.*?)"""',source,re.S).group(1)

def test_retained_verified_identity_required_and_no_writer():
    parent=(RUST/"configured_owner_principal.rs").read_text()
    assert "mod earliest_owner_bootstrap_observation;" in parent
    text=(RUST/"earliest_owner_bootstrap_observation.rs").read_text()
    assert "impl VerifiedConfiguredOwner<'_>" in text
    assert "self.current_identity(store)" in text
    assert "MissingWritableCustody" in text
    assert "tie_count != 1" in text
    assert "created_at.is_finite()" in text
    assert "facts.user_id()" in text and "facts.username()" in text and "facts.role()" in text
    assert "ORDER BY created_at LIMIT 2" in query()
    for forbidden in ("password", "api_tokens", "INSERT ", "UPDATE ", "DELETE ", "BEGIN IMMEDIATE", "AdmittedOwner"):
        assert forbidden not in text

@pytest.mark.parametrize("owners,settings,expected",[
    ([("first","fixture","owner",1),("second","fixture2","owner",2)], ["first"], True),
    ([("first","fixture","owner",1),("second","fixture2","owner",2)], ["second"], False),
    ([("first","fixture","owner",1),("second","fixture2","owner",1)], ["first"], False),
    ([("early-user","fixture0","user",0),("first","fixture","owner",1)], ["first"], True),
    ([("first","fixture","owner",1)], [], False),
    ([("first","fixture","owner",1)], ["missing"], False),
    ([("first","fixture","owner",1)], ["first","first"], False),
    ([("first","fixture","owner","not-a-number")], ["first"], False),
])
def test_exact_read_only_catalogue_query_against_fictional_legacy(owners,settings,expected):
    with sqlite3.connect(":memory:") as db:
        db.execute("CREATE TABLE users(id TEXT,username TEXT,role TEXT,created_at REAL)")
        db.execute("CREATE TABLE settings(key TEXT,value TEXT)")
        db.executemany("INSERT INTO users VALUES(?,?,?,?)",owners)
        db.executemany("INSERT INTO settings VALUES('service_owner_user_id',?)",[(s,) for s in settings])
        db.execute("PRAGMA query_only=ON")
        before=db.total_changes
        rows=db.execute(query()).fetchall()
        def valid(row):
            setting,user,username,role,earliest,created,ties=row
            return (type(setting) is str and setting==user==earliest
                    and type(username) is str and role=="owner"
                    and type(created) in (float,int) and ties==1)
        matched=len(rows)==1 and valid(rows[0])
        assert matched is expected
        if expected: assert db.execute(legacy_query()).fetchone()==(1,)
        assert db.total_changes==before
