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


def test_configured_raw_analysis_policy_uses_actual_verified_target():
    source = (ROOT / "read_configured_metadata.rs").read_text()
    target = (ROOT / "read_configured_metadata_target.rs").read_text()
    dispatch = (ROOT / "read_configured_metadata_owner_dispatch.rs").read_text()
    assert "VerifiedOwnerTarget::AnalysisPolicy" in dispatch
    assert '#[path = "read_configured_metadata_target.rs"]\nmod target;' in source
    assert "target::supported(raw_target)" in source
    assert "Some(Self::AnalysisPolicy)" in target
    assert "is_analysis_policy_path" in target
    assert "return is_analysis_policy_path(parsed.path);" in target
    assert "decoded_conversation_id" in dispatch
    gate = target.split("fn supported", 1)[1].split("fn is_source_upload_status_path", 1)[0]
    assert "ConfiguredMetadataTarget::AnalysisPolicy" in gate
    assert "self.serve_verified(Some(self.bind_verified_request(fact)))" in dispatch
