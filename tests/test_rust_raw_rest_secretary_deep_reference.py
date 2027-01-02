from pathlib import Path
RUST=Path(__file__).resolve().parents[1]/"rust/userio-read-store/src"

def test_secretary_deep_is_actual_durable_selected_post():
    raw=(RUST/"raw_http_head.rs").read_text()
    assert "BodyPolicy::SecretaryDeep" in raw
    assert "RawDispatch::SecretaryDeep" in raw
    effect=(RUST/"native_raw_secretary_deep.rs").read_text()
    assert "same_writer_credential" in effect and "transaction_with_behavior" in effect
    assert "verify_committed" in effect
