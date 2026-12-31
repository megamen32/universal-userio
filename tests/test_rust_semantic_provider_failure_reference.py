"""Exact legacy known provider failure reason reference; no network."""
from pathlib import Path
import ast
ROOT=Path(__file__).resolve().parents[1]
def test_only_legacy_known_wire_and_embedding_failures_are_fallback_candidates():
    source=ast.parse((ROOT/"src/universal_userio/semantic_index.py").read_text())
    legacy={n.value for n in ast.walk(source) if isinstance(n,ast.Constant) and isinstance(n.value,str)}
    native=(ROOT/"rust/userio-read-store/src/semantic_provider_failure_fallback.rs").read_text()
    for reason in ("embeddings unreachable","embedding response identity mismatch","embeddings returned an incomplete batch","qdrant unreachable","qdrant response exceeds limit"):
        assert reason in legacy and reason in native
    assert "EmbeddingResponseError::InvalidNumeric" not in native.split("#[cfg(test)]",1)[0]
    assert "QdrantSearchError::InvalidResponse" not in native.split("#[cfg(test)]",1)[0]
    assert "project_rechecked_current_exact_hits" in native and "project_coverage" in native
    assert "recheck_private_query_snapshot" in native and "attempted" in native
