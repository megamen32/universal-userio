from pathlib import Path
RUST=Path(__file__).resolve().parents[1]/"rust/userio-read-store/src"

def test_direct_rest_claim_log_uses_exact_existing_detail_not_mcp_or_pagination():
    direct=(RUST/"read_staged_direct_metadata.rs").read_text()
    assert "ConfiguredMetadataTarget::WorkspaceClaimLog" in direct.split("fn direct_target",1)[1].split("impl NativeReadRuntimeHandle",1)[0]
    source=(RUST/"read_configured_metadata.rs").read_text()
    block=(RUST/"read_configured_metadata_owner_dispatch.rs").read_text().split("fn finish_generic_owner_metadata(",1)[1]
    assert "selected_target==ConfiguredMetadataTarget::WorkspaceClaimLog" in "".join(block.split())
    assert "parse_claim_event_path(parsed.path)" in block
    assert "observed_direct_capabilities(&snapshot" in block
    assert "claim_log_rest_reply(owner,event_seq,&snapshot)" in "".join(block.split())
    assert "workspace_claim_log_read_in_snapshot(" in source
    assert '"claim":body["claim"],"log":body["log"]' in "".join(source.split())
    assert "workspace claim not found" in source

def test_claim_attempt_sql_remains_owner_scoped_ordered_and_no_credential():
    claim=(RUST/"workspace_claim_log_claim_read.sql").read_text()
    log=(RUST/"workspace_claim_log_attempt_read.sql").read_text()
    assert "lease_token_hash" not in claim and "lease_token_hash" not in log
    assert "user_id=?1" in claim and "user_id=?1" in log
    assert "event_seq=?2" in claim and "event_seq=?2" in log
    assert "ORDER BY id" in log
