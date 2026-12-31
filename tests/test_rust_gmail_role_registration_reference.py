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
