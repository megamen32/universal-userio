from pathlib import Path
RUST=Path(__file__).resolve().parents[1]/"rust/userio-read-store/src"

def test_actual_spa_account_pin_uses_existing_guarded_owner_mutation():
    raw=(RUST/"raw_http_head.rs").read_text()
    assert "BodyPolicy::ConversationAccountPin" in raw and "RawDispatch::ConversationAccountPin" in raw
    effect=(RUST/"native_raw_conversation_account_pin.rs").read_text()
    assert "same_writer_credential" in effect and "stage_account_pin" in effect and "verify_committed" in effect
    assert "conversation_account_pin.sql" in (RUST/"conversation_account_pin.rs").read_text()
