"""Static linkage proof only; actual synthetic raw list contract is Rust."""
from pathlib import Path
ROOT = Path(__file__).resolve().parents[1]


def test_configured_conversation_raw_route_retains_exact_query_and_read_proof():
    source=(ROOT/"rust/userio-read-store/src/read_configured_metadata.rs").read_text()
    target=(ROOT/"rust/userio-read-store/src/read_configured_metadata_target.rs").read_text()
    completion=(ROOT/"rust/userio-read-store/src/read_configured_metadata_completion.rs").read_text()
    dispatch=(ROOT/"rust/userio-read-store/src/read_configured_metadata_owner_dispatch.rs").read_text()
    assert '#[path = "read_configured_metadata_target.rs"]\nmod target;' in source
    assert "target::supported(raw_target)" in source
    assert '"/v1/conversations" => Some(Self::Conversations)' in target
    assert "ConfiguredMetadataTarget::Conversations" in target.split("fn supported", 1)[1]
    assert "VerifiedOwnerTarget::Conversations { query }" in target
    assert "self.finish_generic_owner_metadata(&owner,&capabilities,bound.raw_target,&bound.parsed,bound.target,wire_context,)" in "".join(completion.split())
    assert "parsed.query_pairs()" in dispatch
    assert "VerifiedRawReadFact::from_existing_authority(" in dispatch
    downstream=(ROOT/"rust/userio-read-store/src/concrete_owner_read_service.rs").read_text()
    assert "ScopedConversationListEffects" in downstream
    admission=(ROOT/"rust/userio-read-store/src/verified_read_admission.rs").read_text()
    assert "fn admit_conversation_list" in admission
    assert "self.require_read()" in admission
