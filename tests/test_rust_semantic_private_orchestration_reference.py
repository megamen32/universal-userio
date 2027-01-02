"""Source-order guard for dormant orchestration; no provider or live data."""
from pathlib import Path

RUST = Path(__file__).resolve().parents[1] / "rust/userio-read-store/src/semantic_provider_embedding_post.rs"

def test_actual_retained_orchestrator_orders_all_effect_prerequisites():
    source = RUST.read_text()
    start = source.index("fn execute_private_retained_semantic_response(")
    end = source.index("\n#[path", start)
    body = source[start:end]
    ordered = [
        "require_private_exact_response_mode",
        "prepare_private_semantic_query_metadata",
        "observe_private_semantic_response_coverage",
        "select_private_hybrid_exact_rowids",
        "observe_initial_embedding_selection",
        "select_private_provider_credentials",
        "require_safe_production_api_key",
        "select_private_provider_client_spec",
        "select_private_provider_tls_context",
        "construct_private_semantic_http_agents",
        "prepare_private_embedding_request_shape",
        "execute_private_embedding_post",
        "execute_private_qdrant_post",
        "finish_private_semantic_response",
    ]
    positions = [body.index(name) for name in ordered]
    assert positions == sorted(positions)
    assert body.count(".execute_private_embedding_post(") == 1
    assert body.count(".execute_private_qdrant_post(") == 1
    assert "finish_private_semantic_response(hybrid_exact, coverage)" in body
    assert "unwrap(" not in body and "unwrap_or" not in body
