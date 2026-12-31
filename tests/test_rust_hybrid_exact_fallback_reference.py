"""Legacy hybrid fallback ordering/source guard, synthetic only."""
from pathlib import Path
import ast
ROOT=Path(__file__).resolve().parents[1]
def test_hybrid_fallback_coverage_then_exact_no_reselection():
    legacy=ast.parse((ROOT/"src/universal_userio/search.py").read_text())
    search=next(n for n in legacy.body if isinstance(n,ast.FunctionDef) and n.name=="search_messages")
    source=ast.unparse(search)
    assert source.index("search_coverage_payload(")<source.index("_exact_message_rows(")<source.index("semantic_index.search(")
    root=ROOT/"rust/userio-read-store/src"
    for file in ("semantic_unconfigured_response.rs","semantic_configured_fallback.rs"):
        text=(root/file).read_text()
        assert text.index("project_search_coverage(")<text.index("project_private_hybrid_fallback_in_snapshot(")<text.index("snapshot.rollback()",text.index("project_private_hybrid_fallback_in_snapshot("))
        assert '"results": results' in text or '"results":results' in text
    helper=(root/"hybrid_exact_selection.rs").read_text()
    assert "exact_search_text_page_with_rank_in_snapshot" in helper
    assert "project_rechecked_current_exact_hits" in helper
