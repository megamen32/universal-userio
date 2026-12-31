from pathlib import Path
RUST=Path(__file__).resolve().parents[1]/"rust/userio-read-store/src"

def test_direct_rest_inbox_uses_existing_owner_admission_and_plain_legacy_filter():
    direct=(RUST/"read_staged_direct_metadata.rs").read_text()
    assert "ConfiguredMetadataTarget::Inbox" in direct.split("fn direct_target",1)[1].split("impl NativeReadRuntimeHandle",1)[0]
    source=(RUST/"read_configured_metadata_owner_dispatch.rs").read_text().split("fn finish_generic_owner_metadata(",1)[1]
    assert "selected_target==ConfiguredMetadataTarget::Inbox" in "".join(source.split())
    assert "legacy_http_inbox_channel(&query)" in source
    assert "owner_configured_http_inbox_in_snapshot(" in source
    assert "observed_direct_capabilities(&snapshot" in source
    engine=(RUST/"mcp_inbox_list.rs").read_text().split("fn owner_configured_http_inbox_in_snapshot",1)[1]
    assert "owner_plain_unread_in_snapshot(owner, read, source, 50, snapshot)" in engine
