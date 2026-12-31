"""Source boundary and reuse of the existing legacy historical fixture."""
from pathlib import Path
import json

ROOT=Path(__file__).resolve().parents[1]
CORE=ROOT/"rust/userio-core/src"
READ=ROOT/"rust/userio-read-store/src"

def test_existing_pure_planner_reused_behind_retained_owner_observation():
    core=(CORE/"historical_workspace_identity_plan.rs").read_text()
    assert "pub use historical_workspace_identity_plan::{" in (CORE/"lib.rs").read_text()
    facade=core.split("pub fn project_historical_keys(",1)[1]
    assert "propose_explicit_metadata(" in facade
    assert "observed_telegram_order" in facade
    assert "MetadataPlanError::UnsupportedPeer" in core
    assert "proposed_kind(row)?" in core
    assert "legacy_ambiguity_observed" in facade
    assert "proposed_kind:" not in facade
    source=(READ/"historical_key_retained_projection.rs").read_text()
    assert "mod historical_key_retained_projection;" in (READ/"lib.rs").read_text()
    assert "&ExistingBootstrapObservation" in source
    assert "owner.configured_facts().user_id()" in source
    assert "project_historical_keys(" in source
    assert "MissingVerifiedWriterOwner" in source
    assert "MissingCompleteWriterSnapshot" in source
    assert "MissingObservedOrderProof" in source
    assert "rusqlite" not in source and "execute(" not in source
    assert "MissingPostBasePhase::WorkspacePolicyRowsAndMarker" in (READ/"ordinary_postbase_fixed_constructor.rs").read_text()

def test_existing_fictional_snapshot_key_proposals_never_merge():
    fixture=ROOT/"rust/userio-core/tests/fixtures/historical_workspace_identity_plan.json"
    cases=json.loads(fixture.read_text())
    assert len(cases)>=4
    for case in cases:
        keys=[row["proposed_key"] for row in case["expected"]]
        assert len(keys)==len(set(keys))
        assert set(row["id"] for row in case["expected"])==set(row["id"] for row in case["rows"])
