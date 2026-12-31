"""Execute the full exact legacy workspace policy migration only on toy rows."""
from pathlib import Path
import runpy
from types import SimpleNamespace

ROOT=Path(__file__).resolve().parents[1]
RUST=ROOT/"rust/userio-read-store/src"

def test_composition_reuses_actual_proposal_stages_in_order_without_authority():
    source=(RUST/"workspace_policy_proposal_compose.rs").read_text()
    assert "mod workspace_policy_proposal_compose;" in (RUST/"lib.rs").read_text()
    body=source.split("pub(crate) fn compose_workspace_policy_proposals<'a>(",1)[1]
    expected=["snapshot.phase.marker_present","owner.configured_facts().user_id()",
        "propose_legacy_telegram_peer(","propose_legacy_conversation_kind(",
        "propose_retained_historical_keys(","legacy_ambiguity_observed",
        "propose_legacy_workspace_eligibility("]
    positions=[body.index(name) for name in expected]
    assert positions==sorted(positions)
    for blocker in ("MissingVerifiedWriterOwner","MissingCompleteWriterSnapshot","MissingObservedOrderProof","MissingPolicyEligibilityProof","MissingMarkerProof"):
        assert blocker in source
    assert "rusqlite" not in source and "execute(" not in source
    assert "MissingPostBasePhase::WorkspacePolicyRowsAndMarker" in (RUST/"ordinary_postbase_fixed_constructor.rs").read_text()

def reference():
    return runpy.run_path(str(ROOT/"tests/test_rust_historical_workspace_identity_plan_reference.py"))

def test_full_legacy_peer_kind_key_exclusion_eligibility_order_fictional():
    ref=reference()
    make=ref["row"]
    rows=[
        make("fixture-owner","one","legacy-one","telegram","fixture-account",""),
        make("fixture-owner","two","legacy-two","telegram","fixture-account","42"),
        make("fixture-owner","three","legacy-three","telegram","fixture-account","42"),
    ]
    db=ref["fixture"](rows)
    try:
        db.execute("ALTER TABLE workspace_events DROP COLUMN eligible")
        db.execute("INSERT INTO messages VALUES('fixture-owner','one','telegram','41:fixture',1)")
        for item in rows:
            db.execute("INSERT INTO workspace_events(user_id,source,message_id,conversation_id) VALUES('fixture-owner','telegram',?,?)",("fixture-"+item["id"],item["id"]))
        ref["legacy_method"]()(SimpleNamespace(_connection=db))
        assert [tuple(r) for r in db.execute("SELECT id,peer_id,conversation_kind,conversation_key FROM conversations ORDER BY id")]==[
            ("one","41","direct","telegram:fixture-account:41"),
            ("three","42","unknown","legacy-three"),
            ("two","42","unknown","legacy-two")]
        assert [tuple(r) for r in db.execute("SELECT conversation_id,eligible FROM workspace_events ORDER BY conversation_id")]==[("one",1),("three",0),("two",0)]
        assert [tuple(r) for r in db.execute("SELECT conversation_id FROM workspace_exclusions ORDER BY conversation_id")]==[("three",),("two",)]
    finally:
        db.close()

def test_existing_marker_skips_row_transform_even_when_eligible_added():
    ref=reference()
    db=ref["fixture"]([ref["row"]("fixture-owner","one","legacy-one","telegram","fixture-account","")])
    try:
        db.execute("ALTER TABLE workspace_events DROP COLUMN eligible")
        db.execute("INSERT INTO settings VALUES('workspace_conversation_kind_backfilled_v1','1')")
        db.execute("INSERT INTO messages VALUES('fixture-owner','one','telegram','41:fixture',1)")
        db.execute("INSERT INTO workspace_events(user_id,source,message_id,conversation_id) VALUES('fixture-owner','telegram','fixture-one','one')")
        ref["legacy_method"]()(SimpleNamespace(_connection=db))
        assert tuple(db.execute("SELECT peer_id,conversation_kind,conversation_key FROM conversations").fetchone())==("","unknown","legacy-one")
        assert tuple(db.execute("SELECT eligible FROM workspace_events").fetchone())==(0,)
    finally:
        db.close()
