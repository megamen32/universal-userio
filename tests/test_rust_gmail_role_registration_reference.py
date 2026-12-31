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
