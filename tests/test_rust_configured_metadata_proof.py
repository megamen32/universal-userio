"""Source linkage only; actual verified receipt/handle fixtures are Rust tests."""
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]


def test_exact_private_configured_metadata_path_requires_positive_legacy_facts():
    path = ROOT / "rust/userio-read-store/src/read_configured_metadata.rs"
    source = path.read_text()
    assert 'const READING_TARGET: &str = "/v1/preferences/reading"' in source
    assert 'method != "GET" || raw_target != READING_TARGET' in source
    assert "empty_inbound_registration_witness()" in source
    assert "proves_no_inbound_match_for" in source
    assert source.count(".observe_http_credentials(") == 2
    assert "PrincipalOrigin::ConfiguredService" in source
    assert "observe_configured_capabilities(verified)" in source
    assert "capabilities != bound.capabilities" in source
    assert "std::ptr::eq(self, bound.runtime)" in source
    assert "AdmittedOwner::from_admission(inner_facts.user_id())" in source
    assert "VerifiedOwnerTarget::ReadingPreference { query: &[] }" in source
    assert "self.serve_verified(Some(self.bind_verified_request(fact)))" in source
    assert "pub fn " not in source
    native = (ROOT / "rust/userio-native-server/src/main.rs").read_text()
    assert "verify_private_configured_reading" not in native
