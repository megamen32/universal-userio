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
    assert "Sha256::digest" in rust and "MissingTrustedEndpointResolution" in rust
    assert "ExistingMatrixReadConfig" in rust and "ExistingMatrixSyncScope" in rust and "MatrixSyncHttpClient::" not in rust
    assert "include_own: true" in rust and "limit: 1000" in rust
    assert "prior_sync: Some(row.cursor.clone().unwrap_or_default())" in rust and "reconciliation: row.cursor.is_none()" in rust
