from pathlib import Path
RUST=Path(__file__).resolve().parents[1]/"rust/userio-read-store/src"

def test_secretary_progress_is_actual_service_only_committed_worker_post():
    raw=(RUST/"raw_http_head.rs").read_text()
    assert "BodyPolicy::SecretaryProgress" in raw and "RawDispatch::SecretaryProgress" in raw
    effect=(RUST/"native_raw_secretary_progress.rs").read_text()
    assert "DirectCredential::Configured" in effect
    assert "same_writer_credential" in effect and "verify_committed" in effect
