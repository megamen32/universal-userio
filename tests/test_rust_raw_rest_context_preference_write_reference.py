from pathlib import Path
RUST=Path(__file__).resolve().parents[1]/"rust/userio-read-store/src"

def test_actual_spa_context_post_uses_selected_runtime_and_summary_maintenance():
    raw=(RUST/"raw_http_head.rs").read_text()
    assert "BodyPolicy::ContextPreferenceWrite" in raw and "RawDispatch::ContextPreferenceWrite" in raw
    effect=(RUST/"native_raw_context_preference_write.rs").read_text()
    assert "same_writer_credential" in effect and "verify_committed" in effect
    assert "retained_stage_context_models" in effect
    store=(RUST/"context_preference_mutation.rs").read_text()
    assert "stage_selected_summary_maintenance_receipt" in store
    assert "read_owner_context_policy" in store
