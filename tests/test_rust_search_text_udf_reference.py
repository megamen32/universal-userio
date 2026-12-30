from pathlib import Path
import ast
import json
import re
import sqlite3
import unicodedata

ROOT = Path(__file__).resolve().parents[1]
MODULE = ROOT / "rust/userio-read-store/src/search_text_udf.rs"
FIXTURE = ROOT / "rust/userio-read-store/tests/fixtures/search_text_udf.json"


def legacy_normalizer():
    source = (ROOT / "src/universal_userio/search.py").read_text()
    function = next(x for x in ast.parse(source).body
                    if isinstance(x, ast.FunctionDef) and x.name == "normalize")
    scope = {"re": re, "unicodedata": unicodedata}
    exec(compile(ast.Module(body=[function], type_ignores=[]), "<legacy normalize>", "exec"), scope)
    return scope["normalize"]


def test_native_registration_uses_existing_deterministic_text_contract():
    source = MODULE.read_text()
    assert "normalize_search_text" in source
    assert "ValueRef::Null" in source and "ValueRef::Text" in source
    assert "SQLITE_DETERMINISTIC" in source
    assert 'create_scalar_function(' in source and '"userio_search_text"' in source
    manifest = (ROOT / "rust/userio-read-store/Cargo.toml").read_text()
    assert re.search(r'rusqlite = .*version = "=0\.37\.0".*features = \[[^]]*"functions"', manifest)


def test_legacy_golden_scalar_and_fictional_persisted_trigger():
    normalize = legacy_normalizer()
    cases = json.loads(FIXTURE.read_text())
    with sqlite3.connect(":memory:") as db:
        db.create_function("userio_search_text", 1, normalize, deterministic=True)
        for case in cases:
            assert db.execute("SELECT userio_search_text(?)",(case["input"],)).fetchone() == (case["expected"],)
        function = next(r for r in db.execute("PRAGMA function_list") if r[0] == "userio_search_text")
        assert function[4] == 1 and function[5] & 0x800
        db.execute("CREATE TABLE toy_input(body TEXT,sender TEXT)")
        db.execute("CREATE TABLE toy_result(normalized TEXT)")
        db.execute("""CREATE TRIGGER toy_index AFTER INSERT ON toy_input BEGIN
            INSERT INTO toy_result VALUES(userio_search_text(new.body||' '||new.sender)); END;""")
        db.execute("INSERT INTO toy_input VALUES(?,?)",("Straße ＴＥＳＴ","ЁЖ"))
        db.execute("INSERT INTO toy_input VALUES(?,?)",(None,"not read"))
        assert db.execute("SELECT normalized FROM toy_result ORDER BY rowid").fetchall() == [
            ("strasse test еж",), ("",)]



def test_existing_trigger_inputs_are_text_or_null_after_concatenation():
    source=(ROOT / "src/universal_userio/search.py").read_text()
    assert "userio_search_text(new.body||' '||new.sender)" in source
    assert "userio_search_text(m.body||' '||m.sender)" in source
    assert "c.sender||' '||COALESCE(c.identity_id,'')" in source
    with sqlite3.connect(":memory:") as db:
        for value in (None, "", "toy", 123, 1.25, b"toy"):
            typ=db.execute("SELECT typeof(?||' '||?)",(value,"toy")).fetchone()[0]
            assert typ == ("null" if value is None else "text")
        # No arbitrary Python object stringification is promised by native.
        assert legacy_normalizer()(123) == "123"
        assert legacy_normalizer()(b"toy") != "toy"
