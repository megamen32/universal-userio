from pathlib import Path
RUST=Path(__file__).resolve().parents[1]/"rust/userio-read-store/src"
CORE=RUST.parents[1]/"userio-core/src"
PY=RUST.parents[2]/"src/universal_userio"

def test_raw_claim_is_exact_existing_automatic_read_operation_not_send():
    parser=(RUST/"primary_mcp_triage_write.rs").read_text()
    admit=(RUST/"primary_write_transaction.rs").read_text()
    assert '"userio.workspace.claim" => Some(PrimaryWriteOperation::WorkspaceClaim)' in parser
    # The read-operation whitelist is still in requires_send; its formatting
    # expanded to one variant per line as additional operations were added.
    read_ops=" ".join(admit.split("fn requires_send",1)[1].split("fn tool",1)[0].split())
    assert "!matches!( self, Self::MarkSeen | Self::WorkspaceClaim" in read_ops
    assert "Self::MessagesApprovedReplay" not in read_ops
    gate=admit.split("fn operation_capability_enabled",1)[1].split("fn checked_capability",1)[0]
    assert "if operation.requires_send()" in gate and "capability:read" in gate
    assert "Scope::PersonalFull" in admit and "observe_mcp_tail_refusal(db, now, operation.tool())" in admit
    assert 'Self::WorkspaceClaim => "userio.workspace.claim"' in admit
    assert '"userio.workspace.claim",' not in (CORE/"restricted_route_policy.rs").read_text()
    assert '"userio.workspace.claim": "read"' in (PY/"mcp_catalog.py").read_text()

def test_actual_primary_claim_uses_retained_effect_commit_and_context_before_token_response():
    primary=(RUST/"primary_mcp_activated_effect.rs").read_text()
    wrapper=(RUST/"primary_mcp_workspace_claim.rs").read_text()
    assert "PrimaryWriteOperation::WorkspaceClaim" in primary and "workspace_claim::execute" in primary
    assert "execute_stored_write(" in wrapper and "execute_configured_write(" in wrapper
    assert "stage_automatic_claim(" in wrapper
    assert wrapper.index("verify_committed(")<wrapper.index('"lease_token"')
    assert "current_write_owner(" in wrapper and "project_mcp_claim_event(" in wrapper
    assert '"automatic"' not in wrapper.split("#[cfg(test)]",1)[0]
