"""Source linkage only; actual verified receipt/handle fixtures are Rust tests."""
from pathlib import Path
import re

ROOT = Path(__file__).resolve().parents[1]


def test_exact_private_configured_metadata_path_requires_positive_legacy_facts():
    path = ROOT / "rust/userio-read-store/src/read_configured_metadata.rs"
    source = path.read_text()
    target = path.with_name("read_configured_metadata_target.rs").read_text()
    completion = path.with_name("read_configured_metadata_completion.rs").read_text()
    dispatch = path.with_name("read_configured_metadata_owner_dispatch.rs").read_text()
    all_sources = source + target + completion + dispatch
    expected = {
        "/v1/preferences/reading": ("Reading", "ReadingPreference"),
        "/v1/preferences/ai": ("Ai", "AiPreference"),
        "/v1/preferences/capabilities": ("Capabilities", "CapabilityPreferences"),
        "/v1/preferences/send": ("Send", "SendPreference"),
        "/v1/preferences/context": ("Context", "ContextPreference"),
    }
    assert set(re.findall(r'"(/v1/preferences/[^"]+)"', all_sources)) == set(expected)
    assert '#[path = "read_configured_metadata_target.rs"]\nmod target;' in source
    assert "target::supported(raw_target)" in source
    for route, (variant, verified) in expected.items():
        assert f'"{route}" => Some(Self::{variant})' in target
        assert f'Self::{variant} => "{route}"' in target
        assert f'Self::{variant} => Some(VerifiedOwnerTarget::{verified} {{ query: &[] }})' in target
    assert '_ => None,' in target
    assert "None => false" in target
    assert 'method != "GET"' in source
    assert 'ConfiguredMetadataTarget::from_raw(raw_target).ok_or_else(forbidden)?' in source
    assert '!target.matches_raw(raw_target, &parsed)' in source
    assert 'raw_target == self.raw_target() && parsed.decoded_query.is_empty()' in target
    assert '!bound.target.matches_raw(bound.raw_target, &bound.parsed)' in completion
    assert ': ConfiguredMetadataTarget,' in source
    assert "self.finish_generic_owner_metadata(&owner,&capabilities,bound.raw_target,&bound.parsed,bound.target,wire_context,)" in "".join(completion.split())
    assert "letquery=parsed.query_pairs();" in "".join(dispatch.split())
    assert "selected_target.verified_owner_target(&query).ok_or_else(forbidden)?" in "".join(dispatch.split())
    assert "empty_inbound_registration_witness()" in source
    assert "proves_no_inbound_match_for" in source
    assert all_sources.count(".observe_http_credentials(") == 2
    assert "PrincipalOrigin::ConfiguredService" in source
    assert "observe_configured_capabilities(verified)" in source
    assert "capabilities != bound.capabilities" in completion
    assert "std::ptr::eq(self, bound.runtime)" in completion
    assert "AdmittedOwner::from_admission(inner_facts.user_id())" in completion
    fixture = source.split("#[cfg(test)]\nmod claim_log_rest_tests", 1)[1].split("fn is_conversation_secretary_path", 1)[0]
    assert all_sources.count("AdmittedOwner::from_admission(") - fixture.count("AdmittedOwner::from_admission(") == 1
    # The new exact message-search path and the ordinary verified raw fact
    # use the same observed mask, neither manufactures a resource grant.
    assert all_sources.count("VerifiedCapabilityMask {") == 2
    assert "".join(dispatch.split()).count("VerifiedCapabilityMask{read:capabilities.read,send:capabilities.send,download:capabilities.download,}") == 2
    assert 'inner_facts.role() != "owner"' in completion
    assert "self.serve_verified(Some(self.bind_verified_request(fact)))" in dispatch
    assert "pub fn " not in all_sources
    assert "pub(crate) fn verify_private_configured_metadata" not in all_sources
    assert "pub(super) fn verify_private_configured_metadata" in source
    assert "pub(super) struct BoundConfiguredMetadata" in source
    native = (ROOT / "rust/userio-native-server/src/main.rs").read_text()
    assert "verify_private_configured_reading" not in native
    assert "verify_private_configured_metadata" not in native
    assert "serve_private_configured_metadata" not in native


def test_legacy_configured_service_self_has_actual_closed_native_dispatch():
    # The request still passes the actual configured proof, not a transfer
    # of a personal stored-token or arbitrary resource authority.
    source = (ROOT / "rust/userio-read-store/src/read_configured_metadata.rs").read_text()
    completion = (ROOT / "rust/userio-read-store/src/read_configured_metadata_completion.rs").read_text()
    target = (ROOT / "rust/userio-read-store/src/read_configured_metadata_target.rs").read_text()
    assert '#[path = "read_configured_metadata_target.rs"]\nmod target;' in source
    assert '"/v1/connection-principal" => Some(Self::ConnectionPrincipal)' in target
    assert 'Self::ConnectionPrincipal => "/v1/connection-principal"' in target
    assert '| ConfiguredMetadataTarget::ConnectionPrincipal' in target.split("fn supported", 1)[1]
    assert "if bound.target == ConfiguredMetadataTarget::ConnectionPrincipal" in completion
    assert '"can_manage": false' in completion
    assert '"username": inner_facts.username()' in completion
    assert '"user_id": inner_facts.user_id()' in completion


def test_exact_context_route_reaches_actual_opt_in_raw_dispatch():
    # The retained model-label context is already verified by the existing
    # configured owner runtime; this checks linkage of the actual raw path.
    source = (ROOT / "rust/userio-read-store/src/read_configured_metadata.rs").read_text()
    target = (ROOT / "rust/userio-read-store/src/read_configured_metadata_target.rs").read_text()
    assert '#[path = "read_configured_metadata_target.rs"]\nmod target;' in source
    assert "target::supported(raw_target)" in source
    raw_gate = target.split("fn supported", 1)[1].split("fn is_source_upload_status_path", 1)[0]
    accepted = raw_gate.split(") => true", 1)[0]
    assert "ConfiguredMetadataTarget::Context" in accepted
    assert "Some(ConfiguredMetadataTarget::Context) | None => false" not in raw_gate
    raw = (ROOT / "rust/userio-read-store/src/native_raw_configured_transport.rs").read_text()
    read_mode = " ".join(raw.split("fn read(&self)", 1)[1].split("///", 1)[0].split())
    assert "Self::Read(runtime) => Some(runtime)" in read_mode
    assert "Self::Staged { .. } => None" in read_mode
    ordinary = " ".join(raw.split("pub fn serve_received(", 1)[1].split())
    gate = "if !configured_metadata_target_supported(request.head.raw_target()) { return None; }"
    acquisition = "let Some(runtime) = self.runtime.read() else { return None; };"
    dispatch = "Some(runtime.serve_private_configured_request( request.head.method(), request.head.raw_target(), &headers, ))"
    assert ordinary.index(gate) < ordinary.index(acquisition) < ordinary.index(dispatch)
    context = " ".join(raw.split("pub fn serve_context_wire_received(", 1)[1].split("pub fn serve_dispatch_received(", 1)[0].split())
    context_gate = 'if head.method() != "GET" || head.raw_target() != "/v1/preferences/context" { return Err(forbidden()); }'
    context_acquisition = "let Some(runtime) = self.runtime.read() else { return Err(forbidden()); };"
    context_dispatch = "runtime.serve_private_configured_context_wire(head.method(), head.raw_target(), &headers)"
    assert context.index(context_gate) < context.index(context_acquisition) < context.index(context_dispatch)
