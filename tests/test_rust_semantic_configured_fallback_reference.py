"""Legacy configured fallback source order, no provider or live data."""
from pathlib import Path
import ast
ROOT=Path(__file__).resolve().parents[1]
def test_disabled_identity_still_has_scope_coverage_before_any_effect():
    legacy=ast.parse((ROOT/"src/universal_userio/search.py").read_text())
    coverage=next(n for n in legacy.body if isinstance(n,ast.FunctionDef) and n.name=="search_coverage_payload")
    assert "settings.configured()" in ast.unparse(coverage)
    assert "settings.enabled" not in ast.unparse(coverage)
    source=(ROOT/"rust/userio-read-store/src/semantic_configured_fallback.rs").read_text()
    assert "effective_identity" in source and "observe_snapshot" in source
    assert "observe_configured_pending" in source and "rechecked_snapshot_coverage_owner" in source
    assert '"not_configured"' in source and '"none"' in source
    assert "execute_private_embedding_post" not in source and "execute_private_qdrant_post" not in source
