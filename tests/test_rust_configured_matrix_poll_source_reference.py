"""Actual legacy registered Matrix polling/connector source on fictional metadata only."""
import ast, hashlib, json, os, re, sqlite3
from pathlib import Path
from types import SimpleNamespace
ROOT=Path(__file__).resolve().parents[1]
def legacy_tree():
    return ast.parse((ROOT/"src/universal_userio/account_connections.py").read_text())

def test_exact_registered_owner_matrix_reference_and_cursor_sql():
    tree=legacy_tree()
    legacy_run=next(n for n in ast.walk(tree) if isinstance(n,ast.FunctionDef) and n.name=="run")
    query=next(n.value for n in ast.walk(legacy_run) if isinstance(n,ast.Constant) and isinstance(n.value,str) and "SELECT user_id,id,provider,credential_ref" in n.value)
    rust=(ROOT/"rust/userio-read-store/src/configured_matrix_poll_source.rs").read_text()
    sql=re.search(r'const MATRIX_POLL_QUERY: &str = "(.*?)";',rust,re.S)[1]
    con=sqlite3.connect(":memory:")
    con.executescript("""CREATE TABLE provider_accounts(user_id TEXT,id TEXT,provider TEXT,display_name TEXT,can_read INTEGER,enabled INTEGER,credential_ref TEXT);
        CREATE TABLE user_preferences(user_id TEXT,key TEXT,value TEXT);
        INSERT INTO provider_accounts VALUES('owner','matrix:0000000000000000000000000001','matrix','@a:fixture.invalid',1,1,'connector:aaaaaaaaaaaaaaaaaaaaaaaa'),
         ('owner','matrix:0000000000000000000000000002','matrix','@b:fixture.invalid',1,1,'connector:bbbbbbbbbbbbbbbbbbbbbbbb'),
         ('owner','matrix','matrix','@legacy:fixture.invalid',1,1,'env:fixture'),
         ('owner','disabled','matrix','@disabled:fixture.invalid',1,0,'connector:cccccccccccccccccccccccc'),
         ('other','matrix:0000000000000000000000000001','matrix','@foreign:fixture.invalid',1,1,'connector:dddddddddddddddddddddddd');
        INSERT INTO user_preferences VALUES('other','source_cursor:matrix:0000000000000000000000000001','foreign'),
         ('owner','source_cursor:matrix:0000000000000000000000000002','');""")
    legacy=[(r[0],r[1],r[2],r[3]) for r in con.execute(query) if r[0]=="owner" and r[2]=="matrix"]
    found=con.execute(sql,("owner",)).fetchall()
    assert [(r[0],r[1],r[2],r[6]) for r in found]==legacy
    assert [r[9] for r in found]==[None,""]
    assert all(r[7] in (None,"owner") for r in found)
    compact=re.sub(r"\s+","",rust)
    assert "owner.current_identity(store)" in compact and "observe_configured_capabilities(owner)" in compact

def test_actual_legacy_connector_reference_and_registered_matrix_source(tmp_path):
    tree=legacy_tree()
    cls=next(n for n in ast.walk(tree) if isinstance(n,ast.ClassDef) and n.name=="ConnectorSecrets")
    load=next(n for n in cls.body if isinstance(n,ast.FunctionDef) and n.name=="load")
    id_re=next(n.value for n in tree.body if isinstance(n,ast.Assign) and any(isinstance(t,ast.Name) and t.id=="_ID_RE" for t in n.targets))
    ns={"json":json,"re":re}
    ns["_ID_RE"]=eval(compile(ast.Expression(id_re),"<legacy ref>","eval"),ns)
    exec(compile(ast.Module(body=[load],type_ignores=[]),"<legacy vault>","exec"),ns)
    owner="fictional-owner"; home="https://fixture.invalid"; mx="@fixture:fixture.invalid"
    connect=next(n for n in ast.walk(tree) if isinstance(n,ast.FunctionDef) and n.name=="connect_matrix")
    suffix=next(n.value for n in ast.walk(connect) if isinstance(n,ast.Assign) and any(isinstance(t,ast.Name) and t.id=="suffix" for t in n.targets))
    digest=eval(compile(ast.Expression(suffix),"<legacy id>","eval"),{"hashlib":hashlib,"user_id":owner,"server":home,"actual":mx})
    account="matrix:"+digest
    assert len(digest)==28
    key="a"*24
    record={"provider":"matrix","user_id":owner,"account_id":account,"homeserver":home,"matrix_user_id":mx,"access_token":"fictional-token"}
    file=tmp_path/(key+".json");file.write_text(json.dumps(record));file.chmod(0o600)
    assert ns["load"](SimpleNamespace(root=tmp_path),"connector:"+key,user_id=owner,provider="matrix")==record
    for bad in ("connector:../bad","connector:"+"A"*24,"env:"+key):
        try:ns["load"](SimpleNamespace(root=tmp_path),bad,user_id=owner,provider="matrix")
        except ValueError:pass
        else:raise AssertionError("noncanonical ref accepted")
    # Same-open descriptor leaf identity: replacement cannot preserve old inode.
    fd=os.open(file,os.O_RDONLY|os.O_NOFOLLOW)
    try:
        old=os.fstat(fd)
        replacement=tmp_path/"replace";replacement.write_text(json.dumps(record));replacement.chmod(0o600);replacement.replace(file)
        now=file.stat()
        assert (old.st_dev,old.st_ino)!=(now.st_dev,now.st_ino)
    finally:os.close(fd)
    rust=(ROOT/"rust/userio-read-store/src/configured_matrix_vault_source.rs").read_text()
    assert "USERIO_CONNECTION_SECRETS_DIR" in rust and "USERIO_MATRIX_CRYPTO_ACCOUNTS" in rust
    assert "libc::O_NOFOLLOW" in rust and "MAX_BYTES" in rust and "check_read_leaf" in rust
    assert "Sha256::digest" in rust and "prepare_private_selected_matrix_read" in rust
    assert "ExistingMatrixReadConfig" in rust and "ExistingMatrixSyncScope" in rust and "MatrixSyncHttpClient::" not in rust
    assert "include_own: true" in rust and "limit: 1000" in rust
    assert "prior_sync: Some(row.cursor.clone().unwrap_or_default())" in rust and "reconciliation: row.cursor.is_none()" in rust


def test_actual_matrix_https_and_admin_split_dns_source_fake_only():
    import ipaddress, urllib.parse
    tree=legacy_tree()
    functions=[next(n for n in ast.walk(tree) if isinstance(n,ast.FunctionDef) and n.name==name)
               for name in ("public_hostname","matrix_homeserver")]
    host_re=next(n.value for n in tree.body if isinstance(n,ast.Assign) and any(isinstance(t,ast.Name) and t.id=="_HOST_RE" for t in n.targets))
    calls=[];answers=["8.8.8.8"]
    def fake_dns(host,*args,**kwargs):
        calls.append(host)
        return [(None,None,None,None,(ip,0)) for ip in answers]
    env={}
    ns={"re":re,"socket":SimpleNamespace(getaddrinfo=fake_dns,SOCK_STREAM=1),"ipaddress":ipaddress,
        "urllib":SimpleNamespace(parse=urllib.parse),"os":SimpleNamespace(environ=env)}
    ns["_HOST_RE"]=eval(compile(ast.Expression(host_re),"<legacy host>","eval"),ns)
    exec(compile(ast.Module(body=functions,type_ignores=[]),"<legacy matrix endpoint>","exec"),ns)
    assert ns["matrix_homeserver"](" https://Fixture.Invalid/ ")=="https://fixture.invalid"
    assert calls==["fixture.invalid"]
    answers[:]=["8.8.8.8","127.0.0.1"]
    for raw in ("https://fixture.invalid","http://fixture.invalid","https://fixture.invalid/path","https://user@fixture.invalid"):
        try:ns["matrix_homeserver"](raw)
        except ValueError:pass
        else:raise AssertionError("untrusted endpoint accepted")
    env["USERIO_MATRIX_TRUSTED_HOSTS"]=" other, FIXTURE.LOCAL "
    assert ns["matrix_homeserver"]("https://fixture.local")=="https://fixture.local"
    assert "fixture.local" not in calls
    rust=(ROOT/"rust/userio-read-store/src/configured_matrix_endpoint_binding.rs").read_text()
    assert "USERIO_MATRIX_TRUSTED_HOSTS" in rust and "to_lowercase()" in rust
    assert "public_address(ip)" in rust and "same_address_set" in rust
    assert "to_socket_addrs()" in rust and "RetainedMatrixEndpoint" in rust
    assert 'strip_prefix("https://")' in rust
    assert "netloc != self.netloc" in rust and "self.addresses.clone()" in rust
    assert all(term in rust for term in (".redirects(0)",".try_proxy_from_env(false)",".https_only(true)",".max_idle_connections(0)",".resolver(resolver)"))
    assert "MAX_SYNC_BYTES + 1" in rust and "MatrixSyncHttpClient::with_runner" in rust
    assert "../../userio-provider-http/src/matrix_gap.rs" in rust
    assert "recheck_expected_cursor" in rust and "CapturedMatrixSync" in rust


def test_private_fixed_sync_single_attempt_receipt_source():
    source=(ROOT/"rust/userio-read-store/src/configured_matrix_endpoint_binding.rs").read_text()
    compact=re.sub(r"\s+","",source)
    assert re.search(r"read_verified_once\(&mutself.attempted,\|\|endpoint.recheck\(\),\|\|\{?self.client.read\(\)",compact)
    assert compact.index("check().map_err(PrivateMatrixSyncError::Proof)?;") < compact.index("*attempted=true;") < compact.index("letresponse=effect()")
    assert "check().map_err(PrivateMatrixSyncError::Proof)?;Ok(response)" in compact
    assert "CapturedMatrixSync" in source and "response: MatrixSyncReceipt" in source
    assert "next_batch getter" in source and "set_cursor(" not in source and "pub fn " not in source
    provider=(ROOT/"rust/userio-provider-http/src/matrix_gap.rs").read_text()
    assert "/_matrix/client/v3/sync?timeout=0" in provider and 'url.push_str("&since=")' in provider
    assert "pub(super) fn with_runner" in provider


def test_actual_matrix_selected_slot_only_loads_its_current_reference(monkeypatch):
    from universal_userio.account_connections import UserAccountPoller
    selected={"user_id":"fictional-owner","id":"matrix:fixture-selected","provider":"matrix","credential_ref":"connector:aaaaaaaaaaaaaaaaaaaaaaaa"}
    other={"user_id":"fictional-owner","id":"matrix:fixture-other","provider":"matrix","credential_ref":"connector:bbbbbbbbbbbbbbbbbbbbbbbb"}
    rows=[dict(selected,enabled=True,capabilities=["read"]),dict(other,enabled=True,capabilities=["read"])]
    calls=[]
    class Store:
        def accounts(self,*,user_id):
            assert user_id=="fictional-owner"
            return rows
    class Vault:
        def load(self,reference,*,user_id,provider):
            calls.append(("vault",reference,user_id,provider))
            return {"account_id":selected["id"],"user_id":user_id,"provider":provider}
    poller=UserAccountPoller(SimpleNamespace(_store=Store()),vault=Vault())
    monkeypatch.setattr(poller,"poll_matrix",lambda secret:calls.append(("poll",secret["account_id"])))
    poller.poll_registered(selected)
    assert calls==[("vault",selected["credential_ref"],selected["user_id"],"matrix"),("poll",selected["id"])]
    calls.clear()
    rows[0]["capabilities"]=[]
    poller.poll_registered(selected)
    assert calls==[]
    rows[0]["capabilities"]=["read"]
    rows[0]["credential_ref"]=other["credential_ref"]
    poller.poll_registered(selected)
    assert calls==[]
    source=(ROOT/"rust/userio-read-store/src/configured_matrix_vault_source.rs").read_text()
    assert "prepare_private_existing_matrix_reads" not in source
    assert "prepare_private_selected_matrix_read" in source
    assert "with_verified_selected_row" in source
