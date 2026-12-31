"""Static linkage proof only; actual synthetic raw list contract is Rust."""
from pathlib import Path
ROOT = Path(__file__).resolve().parents[1]


def test_configured_conversation_raw_route_retains_exact_query_and_read_proof():
    source=(ROOT/"rust/userio-read-store/src/read_configured_metadata.rs").read_text()
    completion=(ROOT/"rust/userio-read-store/src/read_configured_metadata_completion.rs").read_text()
    assert '"/v1/conversations" => Some(Self::Conversations)' in source
    assert "ConfiguredMetadataTarget::Conversations" in source
    assert "VerifiedOwnerTarget::Conversations { query }" in source
    assert "bound.parsed.query_pairs()" in completion
    assert "VerifiedRawReadFact::from_existing_authority(" in completion
    downstream=(ROOT/"rust/userio-read-store/src/concrete_owner_read_service.rs").read_text()
    assert "ScopedConversationListEffects" in downstream
    admission=(ROOT/"rust/userio-read-store/src/verified_read_admission.rs").read_text()
    assert "fn admit_conversation_list" in admission
    assert "self.require_read()" in admission
