from pathlib import Path
RUST=Path(__file__).resolve().parents[1]/"rust/userio-read-store/src"

def test_actual_spa_analysis_policy_is_existing_local_settings_transaction():
    raw=(RUST/"raw_http_head.rs").read_text()
    assert "BodyPolicy::AnalysisPolicyWrite" in raw and "RawDispatch::AnalysisPolicyWrite" in raw
    effect=(RUST/"native_raw_analysis_policy_write.rs").read_text()
    assert "same_writer_credential" in effect and "stage_web_analysis_policy" in effect
    assert "verify_committed" in effect
    assert "ReadCapabilityFact::Enabled" not in effect
