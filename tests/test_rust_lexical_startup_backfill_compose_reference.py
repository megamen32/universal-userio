"""Existing actual legacy candidate trace and the dormant composition boundary."""
from pathlib import Path
import runpy
import threading
from types import SimpleNamespace

ROOT=Path(__file__).resolve().parents[1]
RUST=ROOT/"rust/userio-read-store/src"

def test_existing_custody_and_candidate_plan_connected_no_complete_marker_proposal():
    source=(RUST/"search_startup_backfill_compose.rs").read_text()
    assert "mod search_startup_backfill_compose;" in (RUST/"search_normalization_custody.rs").read_text()
    for fragment in ("impl SearchNormalizationCustody<'_>",".observe_existing_initialization()",
        "&ExistingBootstrapObservation","owner.configured_facts().user_id()",
        "LegacyStructureSkip(ObservedLegacyMarker::ExactOne)","LegacyStructureSkip(ObservedLegacyMarker::ExactZero)",
        'Some("0")',"plan_backfill(","requested_limit.clamp(1, 10_000)",
        "ExistingOneObservedNoWrite","WithheldUntilCompleteGlobalCorpusAndConfirmedEffects",
        "MissingSameStoreWriterOwnerProof","MissingCompleteGlobalCorpus","MissingConfirmedWriterEffects"):
        assert fragment in source
    for forbidden in ("rusqlite","execute(","UPDATE ","INSERT ","ProposeCompleteMarker"):
        assert forbidden not in source
    assert "MissingPostBasePhase::LexicalReadyMarkerAndExistingSchemaProof" in (RUST/"ordinary_postbase_fixed_constructor.rs").read_text()

def test_actual_legacy_short_vs_full_batch_and_marker1_are_distinct():
    ref=runpy.run_path(str(ROOT/"tests/test_rust_search_backfill_private_plan_reference.py"))
    for marker,limit,expected_count,legacy_complete in [("0",1,1,False),("0",10001,4,True),("1",10,0,True)]:
        capture=ref["CandidateCapture"](marker)
        try:
            result=ref["legacy"]()["backfill_search"](SimpleNamespace(_lock=threading.Lock(),_connection=capture),limit=limit)
            assert result=={"inserted":expected_count,"complete":legacy_complete}
            assert len(capture.rows)==expected_count
            # The actual legacy trace intercepts every write. Candidate count
            # is not evidence that these effects happened in the real store.
            assert capture.db.execute("SELECT COUNT(*) FROM search_documents").fetchone()==(2,)
            assert capture.db.execute("SELECT value FROM search_index_state WHERE key='text_backfill_complete'").fetchone()==(marker,)
        finally: capture.db.close()
