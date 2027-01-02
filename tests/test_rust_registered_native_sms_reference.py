"""Exact unique enabled/read-capable legacy native category, fictional metadata only."""
import re
import sqlite3
from pathlib import Path
ROOT=Path(__file__).resolve().parents[1]
def test_exact_unique_native_read_category_and_same_owner():
    source=(ROOT/"rust/userio-read-store/src/registered_native_sms_account.rs").read_text()
    sql=re.search(r'"(SELECT user_id,id,provider,display_name,can_read,can_reply,enabled.*?LIMIT 2)"',source,re.S)[1]
    legacy=(ROOT/"src/universal_userio/sms_ingress.py").read_text()
    http=(ROOT/"src/universal_userio/http_api.py").read_text()
    store=(ROOT/"src/universal_userio/store.py").read_text()
    assert "native_allowed=[a for a in native_registered if a.get('enabled') and 'read' in a.get('capabilities',[])]" in legacy
    assert "native_allowed[0] if len(native_allowed)==1 else None" in legacy
    assert "credential_ref=='sms-native:default'" in http
    assert "FROM provider_accounts WHERE user_id=? ORDER BY id" in store
    con=sqlite3.connect(":memory:")
    con.execute("CREATE TABLE provider_accounts(user_id TEXT,id TEXT,provider TEXT,display_name TEXT,can_read INTEGER,can_reply INTEGER,enabled INTEGER,credential_ref TEXT)")
    rows=[("owner","a","sms","fixture",1,0,1,"sms-agent:x"),("owner","b","sms","fixture",1,0,1,"sms-native:default"),("owner","c","sms","fixture",1,0,1,"sms-native:default"),("owner","aa","sms","fixture",1,0,0,"sms-native:default"),("owner","a0","sms","fixture",0,0,1,"sms-native:default"),("foreign","a","sms","fixture",1,0,1,"sms-native:default"),("owner","ab","matrix","fixture",1,0,1,"sms-native:default")]
    con.executemany("INSERT INTO provider_accounts VALUES (?,?,?,?,?,?,?,?)",rows)
    projected=con.execute(sql,("owner",)).fetchall()
    expected=next(r for r in sorted(rows,key=lambda r:r[1]) if r[0]=="owner" and r[2]=="sms" and r[4] and r[6] and r[7]=="sms-native:default")
    assert projected[0]==expected[:7]
    assert [r[1] for r in projected]==["b","c"] and all(len(r)==7 for r in projected)
    assert "return Err(AmbiguousAccount);" in source
    con.execute("UPDATE provider_accounts SET can_read=0 WHERE user_id='owner' AND id='c'")
    assert [r[1] for r in con.execute(sql,("owner",)).fetchall()]==["b"]
    assert con.execute(sql,("missing",)).fetchall()==[]
    assert "std::ptr::eq(self.store, store)" in source
    assert "PRAGMA query_only" in source and "row.can_read" in source

def test_protected_gateway_role_matches_actual_legacy_sources_without_client():
    runtime=(ROOT/"src/universal_userio/runtime.py").read_text()
    worker=(ROOT/"src/universal_userio/sms_ingress.py").read_text()
    gateway=(ROOT/"src/universal_userio/channels/sms_gateway.py").read_text()
    source=(ROOT/"rust/userio-native-server/src/sms_native_provider_selection.rs").read_text()
    assert 'environment.get("USERIO_SMS_GATEWAY_URL", "").strip()' in runtime
    assert 'os.environ["USERIO_SMS_GATEWAY_URL"]' in worker and 'os.environ["USERIO_SMS_GATEWAY_TOKEN"]' in worker
    assert "url.rstrip('/'), token" in gateway
    assert "same_secret(core_token, worker_token)" in source
    assert "same_secret(core_api, worker_api)" in source
    assert ".checked()" in source and "binding: Err(MissingBinding)" in source
    assert "from_existing_config(" not in source and "read_native_history(" not in source
