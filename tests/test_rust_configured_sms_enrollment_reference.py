"""Exact legacy SMS default selection and durable considered marker fiction."""
import ast,re,sqlite3
from pathlib import Path
ROOT=Path(__file__).resolve().parents[1]
def test_exact_legacy_owner_selection_and_considered_marker():
    runtime=ast.parse((ROOT/"src/universal_userio/runtime.py").read_text())
    source=next(n for n in ast.walk(runtime) if isinstance(n,ast.FunctionDef) and n.name=="enroll_configured_legacy_accounts")
    ns={"SQLiteUserIOStore":object,"Mapping":dict}
    exec(compile(ast.Module(body=[source],type_ignores=[]),"<legacy>","exec"),ns)
    class Store:
        default_user_id="fictional-owner"
        def enroll_legacy_default_account(self,**kw):self.observed=kw
    for env,expected in [({},"fictional-owner"),({"USERIO_SMS_USER_ID":" other "},"other")]:
        s=Store();ns["enroll_configured_legacy_accounts"](s,env,sms_gateway=object())
        assert s.observed["user_id"]==expected and s.observed["credential_ref"]=="sms-native:default"
    source=(ROOT/"rust/userio-read-store/src/configured_sms_enrollment_observation.rs").read_text()
    sql=re.search(r'const CURRENT_DEFAULT_QUERY: &str = "(.*?)";',source,re.S)[1]
    con=sqlite3.connect(":memory:")
    con.execute("CREATE TABLE legacy_default_account_enrollments(user_id TEXT,provider TEXT)")
    con.execute("CREATE TABLE provider_accounts(user_id TEXT,id TEXT,provider TEXT,can_read INTEGER,can_reply INTEGER,enabled INTEGER,credential_ref TEXT)")
    con.execute("INSERT INTO legacy_default_account_enrollments VALUES('fictional-owner','sms')")
    row=con.execute(sql,("fictional-owner",)).fetchone()
    assert row[1] is None and row[-1]==0
    con.execute("INSERT INTO provider_accounts VALUES('other','sms','sms',1,1,1,'sms-native:default')")
    assert con.execute(sql,("fictional-owner",)).fetchone()[1] is None
    con.execute("INSERT INTO provider_accounts VALUES('fictional-owner','sms','sms',1,1,1,'sms-native:default')")
    assert con.execute(sql,("fictional-owner",)).fetchone()==("fictional-owner","fictional-owner","sms","sms",1,1,1,1)
    assert "owner.current_identity(store)" in source and "observe_earliest_bootstrap(store)" in source
    assert "USERIO_SMS_USER_ID" in source and "ExistingInboundScope" not in source
