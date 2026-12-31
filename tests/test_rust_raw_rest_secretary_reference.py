from pathlib import Path
RUST=Path(__file__).resolve().parents[1]/"rust/userio-read-store/src"

def test_secretary_get_has_real_finite_owner_snapshot_route():
    direct=(RUST/"read_staged_direct_metadata.rs").read_text()
    assert "ConfiguredMetadataTarget::ConversationSecretary" in direct.split("fn direct_target",1)[1].split("impl NativeReadRuntimeHandle",1)[0]
    source=(RUST/"read_configured_metadata.rs").read_text()
    dispatch=(RUST/"read_configured_metadata_owner_dispatch.rs").read_text()
    assert "ConversationSecretary" in source and "secretary_overview_reply" in dispatch
