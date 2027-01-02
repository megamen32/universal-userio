"""Legacy empty/unconfigured envelope reference, synthetic AST only."""
from pathlib import Path
import ast

ROOT = Path(__file__).resolve().parents[1]
def test_legacy_empty_and_not_configured_response_shape():
    module = ast.parse((ROOT / "src/universal_userio/search.py").read_text())
    search = next(n for n in module.body if isinstance(n, ast.FunctionDef) and n.name == "search_messages")
    mode = next(n for n in module.body if isinstance(n, ast.FunctionDef) and n.name == "_mode_used")
    empty = next(n.value for n in ast.walk(search) if isinstance(n, ast.Return)
                 and isinstance(n.value, ast.Dict)
                 and any(isinstance(v, ast.Constant) and v.value == "none" for v in n.value.values))
    ns = {"coverage": {"text": {"messages": 3, "conversations": 2, "exact": True}}, "Mapping": dict, "Sequence": list, "Any": object}
    exec(compile(ast.Module(body=[mode], type_ignores=[]), "legacy", "exec"), ns)
    got = eval(compile(ast.Expression(empty), "legacy", "eval"), ns)
    assert got == {"results": [], "coverage": ns["coverage"], "mode_used": "none", "semantic": {"available": False}}
    assert ns["_mode_used"]({"available": False, "reason": "not_configured"}, "semantic", []) == "text"
    native = (ROOT / "rust/userio-read-store/src/semantic_unconfigured_response.rs").read_text()
    assert '"not_configured"' in native and '"none"' in native and '"text"' in native
    assert "CoverageConfiguration::NotConfigured" in native
    assert "observe_text_in_snapshot" in native
    assert "effective_identity" in native and "rechecked_snapshot_coverage_owner" in native

def test_actual_native_text_count_matches_legacy_and_excludes_foreign_deleted_blank():
    import re
    import sqlite3
    source = ast.parse((ROOT / "src/universal_userio/search.py").read_text())
    legacy = next(n for n in source.body if isinstance(n, ast.FunctionDef) and n.name == "text_coverage")
    ns = {"Any": object}
    exec(compile(ast.Module(body=[legacy],type_ignores=[]),"legacy","exec"),ns)
    db = sqlite3.connect(":memory:")
    db.executescript("""
      CREATE TABLE messages(user_id TEXT, deleted_at REAL, body TEXT);
      CREATE TABLE conversations(user_id TEXT);
      INSERT INTO messages VALUES('owner',NULL,'toy'),('owner',1,'deleted'),('owner',NULL,'   '),('other',NULL,'foreign');
      INSERT INTO conversations VALUES('owner'),('other'),('other');
    """)
    class ToyStore:
        def _read_connection(self):
            return db
    native = (ROOT / "rust/userio-read-store/src/search_text_coverage_cache.rs").read_text()
    sql = re.search(r'"SELECT\s+\(SELECT COUNT\(\*\) FROM main.messages.*?FROM main.conversations WHERE user_id=\?1 COLLATE BINARY\)"', native, re.S).group()[1:-1]
    for owner, expected in [("owner",(1,1)),("other",(1,2)),("unknown",(0,0))]:
        got = db.execute(sql,(owner,)).fetchone()
        py = ns["text_coverage"](ToyStore(),user_id=owner)
        assert got == expected == (py["messages"],py["conversations"])
