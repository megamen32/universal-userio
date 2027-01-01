from pathlib import Path
RUST=Path(__file__).resolve().parents[1]/"rust/userio-read-store/src"

def test_secretary_get_has_real_finite_owner_snapshot_route():
    direct=(RUST/"read_staged_direct_metadata.rs").read_text()
    assert "ConfiguredMetadataTarget::ConversationSecretary" in direct.split("fn direct_target",1)[1].split("impl NativeReadRuntimeHandle",1)[0]
    source=(RUST/"read_configured_metadata.rs").read_text()
    dispatch=(RUST/"read_configured_metadata_owner_dispatch.rs").read_text()
    target=(RUST/"read_configured_metadata_target.rs").read_text()
    assert '#[path = "read_configured_metadata_target.rs"]' in source and "mod target;" in source
    assert "ConfiguredMetadataTarget::ConversationSecretary" in target.split("fn supported",1)[1]
    assert "Some(Self::ConversationSecretary)" in target and "is_conversation_secretary_path(" in target
    assert 'path.starts_with("/v1/conversations/") && path.ends_with("/secretary")' in source
    assert "target.matches_raw(raw_target, &parsed)" in source
    branch=dispatch.split("if selected_target == ConfiguredMetadataTarget::ConversationSecretary",1)[1].split("if selected_target ==",1)[0]
    assert branch.index('if role != "owner"') < branch.index("secretary_overview_reply(owner, &id, &snapshot)")
    assert branch.index("if !capabilities.read") < branch.index("secretary_overview_reply(owner, &id, &snapshot)")
    assert branch.index("observed_direct_capabilities(&snapshot, owner.user_id())") < branch.index("secretary_overview_reply(owner, &id, &snapshot)")
    assert 'decoded_conversation_id(parsed.path, "/secretary")' in branch
    assert branch.index("secretary_overview_reply(owner, &id, &snapshot)") < branch.index("snapshot.commit()")
