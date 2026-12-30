"""Source linkage guard; actual same-runtime handle parity is a separate Rust fixture."""
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1] / "rust/userio-read-store/src"


def test_existing_analysis_policy_classifier_shared_with_concrete_dependency_selector():
    router = (ROOT / "owner_read_router.rs").read_text()
    concrete = (ROOT / "concrete_owner_read_service.rs").read_text()
    assert "pub(crate) fn is_analysis_policy_path(path: &str) -> bool" in router
    assert 'path.starts_with("/v1/conversations/") && path.ends_with("/analysis-policy")' in router
    assert "if is_analysis_policy_path(path)" in router
    assert "!is_analysis_policy_path(path)" in concrete
    assert 'admission.admit_analysis_policy_route(path, decoded_query)' in router
    assert 'admission.admit_analysis_policy_selection(path, &id, decoded_query)' in router
    assert "std::ptr::eq(owner, selected)" in router
