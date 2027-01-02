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

def test_same_store_private_primary_process_gateway_config_source_only():
    source=(ROOT/"rust/userio-read-store/src/configured_sms_provider_config.rs").read_text()
    assert "impl<'owner, 'store> ObservedConfiguredSmsDefault" in source
    assert source.count("self.recheck()") >= 2
    assert 'select("USERIO_SMS_GATEWAY_URL")' in source and 'select("USERIO_SMS_GATEWAY_TOKEN")' in source
    assert "same_config(&config, &reselected)" in source
    assert "ct_eq" in source and ".checked()" in source
    assert "ExistingInboundScope::GatewayAccount" in source and "SmsInboundHttpClient::from_existing_config" in source
    bound=source.split("fn bind_checked(",1)[1].split("#[cfg(test)]",1)[0]
    assert bound.index("check_current_default") < bound.index("SmsInboundHttpClient::from_existing_config")
    assert bound.index("self.check_read_capability()") < bound.index("SmsInboundHttpClient::from_existing_config")
    assert "read_native_history(" not in source and "set_cursor(" not in source


def test_exact_fixed_legacy_sms_cursor_and_private_read_source():
    source=(ROOT/"rust/userio-read-store/src/configured_sms_history_read.rs").read_text()
    legacy=(ROOT/"src/universal_userio/sms_ingress.py").read_text()
    assert "cursor_key='sms-native-history:'+str(native['id'])" in legacy
    sql=re.search(r'const FIXED_CURSOR_QUERY: &str = "(.*?)";',source,re.S)[1]
    con=sqlite3.connect(":memory:")
    con.execute("CREATE TABLE user_preferences(user_id TEXT,key TEXT,value TEXT)")
    con.executemany("INSERT INTO user_preferences VALUES (?,?,?)",[
        ("other","source_cursor:sms-native-history:sms","foreign"),
        ("owner","source_cursor:sms-native-history:other","wrong"),
        ("owner","source_cursor:sms-native-history:sms","fictional-current")])
    assert con.execute(sql,("owner",)).fetchall()==[("owner","source_cursor:sms-native-history:sms","fictional-current")]
    assert con.execute(sql,("missing",)).fetchall()==[]
    method=source.split("fn read_current_history",1)[1].split("pub(crate) fn run_selected_sms_history(",1)[0]
    assert method.count("recheck_history_proof()") == 3
    assert method.count("observe_cursor(&self.proof)") == 3
    assert "read_native_history(&observed.cursor, timezone)" in method
    assert "set_cursor(" not in source and "send_message(" not in source

def test_actual_legacy_sms_failure_schedule_and_pending_sink_block():
    tree=ast.parse((ROOT/"src/universal_userio/sms_ingress.py").read_text())
    main=next(n for n in ast.walk(tree) if isinstance(n,ast.FunctionDef) and n.name=="main")
    delay=next(n.value for n in ast.walk(main) if isinstance(n,ast.Assign) and any(isinstance(t,ast.Name) and t.id=="delay" for t in n.targets))
    expression=compile(ast.Expression(delay),"<legacy-delay>","eval")
    assert [eval(expression,{"interval":5.0,"failures":n}) for n in range(1,8)]==[5,5,8,16,32,60,60]
    source=(ROOT/"rust/userio-read-store/src/configured_sms_worker_step.rs").read_text()
    assert "read_current_history(timezone)" in source
    assert "captured_without_sink()" in source and "MissingVerifiedWriterReceipt" in source
    assert "self.failures = 0" not in source and "cursor_candidate(" not in source
    assert "set_cursor(" not in source and "send_message(" not in source
