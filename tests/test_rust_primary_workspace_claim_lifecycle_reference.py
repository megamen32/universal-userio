from pathlib import Path
RUST=Path(__file__).resolve().parents[1]/"rust/userio-read-store/src"

def test_raw_existing_lifecycle_exact_read_gated_tools():
    parser=(RUST/"primary_mcp_triage_write.rs").read_text()
    admit=(RUST/"primary_write_transaction.rs").read_text()
    for name in ("Renew","Complete","Fail"):
        tool="userio.workspace."+name.lower()
        assert f'"{tool}" => Some(PrimaryWriteOperation::Workspace{name})' in parser
        assert f'Self::Workspace{name} => "{tool}"' in admit
        assert f'| Self::Workspace{name}' in admit
    assert "workspace_claim::execute_transition" in (RUST/"primary_mcp_activated_effect.rs").read_text()

def test_lifecycle_reuses_same_admitted_transaction_and_exact_receipt_before_reply():
    core=(RUST/"workspace_claim_transition.rs").read_text()
    wrapper=(RUST/"primary_mcp_workspace_claim.rs").read_text()
    assert "pub(crate) fn stage_transition(" in core
    stage=core.split("pub(crate) fn stage_transition(",1)[1].split("impl StagedTransition",1)[0]
    assert "ct_eq" in stage and "expires_at <= now" in stage and "workspace_claim_transition_log.sql" in stage
    assert "transaction_with_behavior" not in stage and "tx.commit()" not in stage
    assert "stage_transition(" in wrapper and "verify_transition_committed(" in wrapper
    assert "workspace claim lease expired" in wrapper and "workspace claim ownership mismatch" in wrapper
