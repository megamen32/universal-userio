from pathlib import Path
RUST=Path(__file__).resolve().parents[1]/"rust/userio-read-store/src"

def test_raw_rest_workspace_claim_has_finite_existing_paths_and_distinct_body_policy():
    raw=(RUST/"raw_http_head.rs").read_text()
    transport=(RUST/"native_raw_configured_transport.rs").read_text()
    assert "BodyPolicy::WorkspaceClaim" in raw and "workspace_claim_route(" in raw
    for route in ('"/v1/workspace/claims"','"renew"','"complete"','"fail"'):
        assert route in raw
    assert "RawDispatch::WorkspaceClaim" in transport and "workspace_claim::serve_workspace_claim" in transport

def test_actual_rest_direct_credentials_rechecked_same_writer_and_full_context():
    source=(RUST/"native_raw_workspace_claim.rs").read_text()
    for gate in ("observe_http_credentials(","observe_configured_write_owner(","match_stored_bearer(","observe_web_session_in_write_transaction(","StoredHttpStage::PostOuter"):
        assert gate in source
    assert "observe_mcp_tail_refusal" not in source and "PrimaryPrincipalPair" not in source
    assert "stage_automatic_claim(" in source and "stage_transition(" in source
    assert source.index("tx.commit()")<source.index("verify_committed(")<source.index('"lease_token":receipt.lease_token')
    assert "project_mcp_claim_event" not in source
