"""Exact legacy Gmail account list, selected role defaults and category SQL using fiction."""
import ast,re,sqlite3
from pathlib import Path
ROOT=Path(__file__).resolve().parents[1]
def test_actual_alias_file_parser_and_source_fictional(tmp_path):
    tree=ast.parse((ROOT/"src/universal_userio/gmail_ingress.py").read_text())
    fn=next(n for n in ast.walk(tree) if isinstance(n,ast.FunctionDef) and n.name=="accounts_from_file")
    source=next(n for n in ast.walk(ast.parse((ROOT/"src/universal_userio/channels/gmail.py").read_text())) if isinstance(n,ast.FunctionDef) and n.name=="_source")
    ns={"Path":Path}
    exec(compile(ast.Module(body=[fn,source],type_ignores=[]),"<legacy>","exec"),ns)
    f=tmp_path/"fictional";f.write_text(" # fixture\n other-1 \ngmail\nA_2\n")
    aliases=ns["accounts_from_file"](f)
    assert aliases==("other-1","gmail","A_2")
    assert [ns["_source"](a) for a in aliases]==["gmail:other-1","gmail","gmail:A_2"]
    rust=(ROOT/"rust/userio-core/src/gmail_role_aliases.rs").read_text()
    assert "seen.insert(line)" in rust and "starts_with('#')" in rust

def test_registered_category_exact_fixed_owner_and_alias_only():
    source=(ROOT/"rust/userio-read-store/src/configured_gmail_registration_observation.rs").read_text()
    sql=re.search(r'const REGISTERED_GMAIL_QUERY: &str = "(.*?)";',source,re.S)[1]
    con=sqlite3.connect(":memory:")
    con.execute("CREATE TABLE provider_accounts(user_id TEXT,id TEXT,provider TEXT,can_read INTEGER,enabled INTEGER,credential_ref TEXT)")
    con.executemany("INSERT INTO provider_accounts VALUES (?,?,?,?,?,?)",[("owner","account","gmail",1,1,"himalaya:fixture"),("other","foreign","gmail",1,1,"himalaya:fixture"),("owner","fallback","gmail",1,1,"other")])
    assert con.execute(sql,("owner","fixture")).fetchall()==[("owner","account","gmail",1,1)]
    assert con.execute(sql,("missing","fixture")).fetchall()==[]
    assert "owner.current_identity(store)" in source
    role=(ROOT/"rust/userio-native-server/src/gmail_role_selection.rs").read_text()
    assert "HIMALAYA_READ_EXECUTABLE" in role and "USERIO_GMAIL_ACCOUNTS_FILE" in role
    custody=(ROOT/"rust/userio-native-server/src/gmail_account_list_custody.rs").read_text()
    assert "libc::O_NOFOLLOW" in custody and "m.nlink() == 1" in custody and "parse_alias_file(&bytes)" in custody

def test_fixed_mailbox_metadata_source_retained_alias_and_no_toml_read():
    source=(ROOT/"rust/userio-native-server/src/gmail_mailbox_config_custody.rs").read_text()
    binding=(ROOT/"rust/userio-native-server/src/backend_process_config_custody.rs").read_text()
    assert all(f'c"{part}"' in source for part in ["home","roomhacker",".config","himalaya","config.toml"])
    assert "m.nlink() == 1" in source and "MAX_TOML_BYTES" in source
    assert "open_path_at" in source and "symlink_metadata" in source and "result.recheck()?" in source
    assert "read_to_end(" not in source and "read_to_string(" not in source
    assert binding.count("contains_selected_alias(alias)?") == 2
    assert "GmailMailboxConfigCustody::select_fixed(alias.clone())" in binding

def test_selected_mailbox_legacy_email_precedence_and_no_password_export(tmp_path):
    import sys
    if sys.version_info[:2] < (3,11):
        # The exact legacy implementation uses tomli fallback on Python3.10.
        import importlib.util
        if importlib.util.find_spec("tomli") is None:
            import pytest
            pytest.skip("legacy TOML fallback not installed")
    tree=ast.parse((ROOT/"src/universal_userio/channels/gmail.py").read_text())
    fn=next(n for n in ast.walk(tree) if isinstance(n,ast.FunctionDef) and n.name=="himalaya_mailbox_addresses")
    from email.utils import parseaddr
    ns={"Path":Path,"parseaddr":parseaddr,"re":re}
    exec(compile(ast.Module(body=[fn],type_ignores=[]),"<legacy>","exec"),ns)
    f=tmp_path/"fictional.toml"
    f.write_text("[accounts.fixture]\nemail=' fixture@example.invalid '\n[accounts.fixture.imap.sasl.plain]\nusername='fallback@example.invalid'\npassword='fictional'\n[accounts.other]\nemail='other@example.invalid'\n")
    assert ns["himalaya_mailbox_addresses"](f,("fixture","missing"))=={"fixture":"fixture@example.invalid","missing":""}
    source=(ROOT/"rust/userio-native-server/src/gmail_mailbox_identity.rs").read_text()
    assert "toml::de::Deserializer::parse" in source and "IgnoredAny" in source
    assert "canonical_sender_address(trimmed)" in source
    assert "O_NOFOLLOW" in source and "MAX_TOML_BYTES" in source
    assert "Command::" not in source and ".spawn(" not in source

def test_actual_legacy_expected_mailbox_display_relation_without_binding():
    from email.utils import parseaddr
    legacy=(ROOT/"src/universal_userio/runtime.py").read_text()
    assert "parseaddr(account['display_name'])[1]==addresses[alias]" in legacy
    source=(ROOT/"rust/userio-read-store/src/configured_gmail_reader_spec.rs").read_text()
    sql=re.search(r'const EXPECTED_MAILBOX_QUERY: &str = "(.*?)";',source,re.S)[1]
    con=sqlite3.connect(":memory:")
    con.execute("CREATE TABLE provider_accounts(user_id TEXT,id TEXT,provider TEXT,display_name TEXT,can_read INTEGER,enabled INTEGER,credential_ref TEXT)")
    con.executemany("INSERT INTO provider_accounts VALUES (?,?,?,?,?,?,?)",[
        ("owner","account","gmail","Fixture <fixture@example.invalid>",1,1,"himalaya:fixture"),
        ("other","account","gmail","other@example.invalid",1,1,"himalaya:fixture")])
    result=con.execute(sql,("owner","account","fixture")).fetchone()
    assert result[:2]==("owner","account") and parseaddr(result[2])[1]=="fixture@example.invalid"
    assert con.execute(sql,("owner","account","other")).fetchall()==[]
    assert "canonical_sender_address(&display)" in source
    assert 'ConfiguredHimalayaProcess::from_existing_config(self.alias.as_str(), "Inbox")' in source
    assert "MissingProtectedMailboxSource" in source and "MissingExactChildConfiguration" in source
    assert "NativeHimalayaRead::from_existing_binding" not in source and ".spawn(" not in source


def test_private_same_source_protected_mailbox_matches_retained_identity():
    source=(ROOT/"rust/userio-read-store/src/configured_gmail_protected_source.rs").read_text()
    reader=(ROOT/"rust/userio-read-store/src/configured_gmail_reader_spec.rs").read_text()
    docker=(ROOT/"Dockerfile").read_text()
    for module in ("protected_descriptor_primitives", "gmail_account_list_custody", "gmail_mailbox_config_custody"):
        assert f'../../userio-native-server/src/{module}.rs' in source
        assert f'rust/userio-native-server/src/{module}.rs' in docker
    assert 'contains_selected_alias(&self.alias)' in source
    assert 'matches_expected(expected)' in source
    assert 'ProtectedMailboxSource::select(&self.registry.alias, &self.expected_address)' in source
    assert 'mailbox.recheck(&self.expected_address)?' in reader
    assert 'MissingExactChildConfiguration' in reader and 'MissingIngressSink' in reader
    assert 'pub(crate) fn retain_protected_mailbox' in source
    assert 'pub fn ' not in source and 'Command::' not in source
    assert 'feature = "gmail-mailbox-config"' in reader


def test_private_gmail_poll_cursor_exact_same_existing_legacy_sql():
    from types import SimpleNamespace
    from contextlib import nullcontext
    tree=ast.parse((ROOT/"src/universal_userio/store.py").read_text())
    functions=[next(n for n in ast.walk(tree) if isinstance(n,ast.FunctionDef) and n.name==name)
               for name in ("_source_filter","recent_message_ids")]
    ns={}
    exec(compile(ast.Module(body=functions,type_ignores=[]),"<legacy cursor source>","exec"),ns)
    con=sqlite3.connect(":memory:")
    con.row_factory=sqlite3.Row
    con.executescript("""CREATE TABLE conversations(user_id TEXT,id TEXT,source TEXT);
        CREATE TABLE messages(user_id TEXT,message_id TEXT,conversation_id TEXT,received_at REAL);
        CREATE TABLE user_preferences(user_id TEXT,key TEXT,value TEXT);
        INSERT INTO conversations VALUES('owner','a','gmail'),('owner','b','gmail:fixture'),('other','a','gmail');
        INSERT INTO messages VALUES('owner','first','a',1),('owner','same','a',2),('owner','same','b',3),('owner','   ','b',4),('other','foreign','a',5);
        INSERT INTO user_preferences VALUES('owner','source_cursor:gmail',''),('owner','source_cursor:gmail:fixture','cursor'),('other','source_cursor:gmail','foreign');""")
    store=SimpleNamespace(_source_filter=ns["_source_filter"],_connection=con,_lock=nullcontext(),_user=lambda uid:uid)
    rust=(ROOT/"rust/userio-read-store/src/source_cursor_read.rs").read_text()
    query=re.search(r'"SELECT m.message_id FROM messages m JOIN conversations c(.*?)LIMIT 500"',rust,re.S)
    assert query
    cursor_query=re.search(r'"(SELECT value FROM user_preferences WHERE user_id=\?1 AND key=\?2)"',rust)[1]
    sql="SELECT m.message_id FROM messages m JOIN conversations c"+query[1]+"LIMIT 500"
    for source in ("gmail","gmail:fixture"):
        where,params=ns["_source_filter"](source)
        # Exact source filter clauses reused in same-store Rust query.
        assert where.strip() in rust
        raw=ns["recent_message_ids"](store,source=source,user_id="owner")
        result=[r[0] for r in con.execute(sql.format(filter=where),["owner",*params])]
        assert result==raw
        assert sorted(set(i for i in result if i.strip()))==(["first","same"] if source=="gmail" else ["same"])
        assert con.execute(cursor_query,("owner",f"source_cursor:{source}")).fetchone()[0]==("" if source=="gmail" else "cursor")
    compact=re.sub(r"\s+","",rust)
    assert "owner.observe_configured_gmail_registration(self,alias)" in compact
    assert "registration.recheck_same_registration()" in compact
    assert "capability.current_values()" in compact
    protected=(ROOT/"rust/userio-read-store/src/configured_gmail_protected_source.rs").read_text()
    assert "self.mailbox.is_none()" in protected and "self.recheck()?" in protected
    assert "struct ObservedGmailPollCursor" in protected and "cursor_write" not in protected


def test_actual_legacy_poll_cycle_order_failure_and_cadence_source():
    from types import SimpleNamespace
    from typing import Mapping
    tree=ast.parse((ROOT/"src/universal_userio/gmail_ingress.py").read_text())
    main=next(n for n in ast.walk(tree) if isinstance(n,ast.FunctionDef) and n.name=="main")
    poll=next(n for n in ast.walk(tree) if isinstance(n,ast.FunctionDef) and n.name=="poll_once")
    ns={"Mapping":Mapping,"HimalayaReader":object,"UserIOIngressClient":object,"MailPollError":RuntimeError,
        "HimalayaCommandError":ValueError,"_source":lambda a:"gmail" if a=="gmail" else "gmail:"+a,
        "log":SimpleNamespace(warning=lambda *a:None,info=lambda *a:None)}
    class PollError(Exception):
        def __init__(self,*,failed):self.failed=failed
    ns["MailPollError"]=PollError
    exec(compile(ast.Module(body=[poll],type_ignores=[]),"<legacy worker>","exec"),ns)
    trace=[]
    class Reader:
        def __init__(self, alias):self.alias=alias
        def poll(self,cursor,*,limit,known_message_ids):
            trace.append(("poll",self.alias,cursor,limit,known_message_ids))
            return ([1,2],"next") if self.alias=="first" else ([3],"next")
    class Sink:
        def cursor(self,s):trace.append(("cursor",s));return "old"
        def recent_message_ids(self,s):return {"known"}
        def send(self,a,m):
            trace.append(("send",a,m))
            if a=="first" and m==2:raise RuntimeError("fictional failure")
        def set_cursor(self,s,c):trace.append(("set",s,c))
    try:ns["poll_once"](Sink(),{"first":Reader("first"),"gmail":Reader("gmail")},limit=100)
    except PollError as error: assert error.failed==1
    else: raise AssertionError("partial failure lost")
    assert trace==[("cursor","gmail:first"),("poll","first","old",100,frozenset({"known"})),
        ("send","first",1),("send","first",2),("cursor","gmail"),
        ("poll","gmail","old",100,frozenset({"known"})),("send","gmail",3),("set","gmail","next")]
    delay=next(n.value for n in ast.walk(main) if isinstance(n,ast.Assign) and any(isinstance(t,ast.Name) and t.id=="delay" for t in n.targets))
    assert [eval(compile(ast.Expression(delay),"<legacy delay>","eval"),{"failures":n,"max_backoff":60.}) for n in range(1,9)]==[2,4,8,16,32,60,60,60]
    source=(ROOT/"rust/userio-native-server/src/gmail_poll_worker_schedule.rs").read_text()
    assert ".selected_order()?" in source and ".iter()" in source and ".enumerate()" in source
    assert "poll_parameters()" in source and "MissingExactChildConfiguration" in source and "MissingVerifiedIngressReceipt" in source
    assert "Command::" not in source and "set_cursor" not in source
    assert "saturating_add(1).min(6)" in source
