"""Actual legacy configured ordinary Telegram inbound credential isolation."""
import json
from pathlib import Path
from types import SimpleNamespace
import pytest
from universal_userio import inbound_connector as inbound

ROOT=Path(__file__).resolve().parents[1]
def test_actual_legacy_passive_inbound_registration_collision_and_rotation(tmp_path):
    one=tmp_path/"one"; other=tmp_path/"other"; out=tmp_path/"out"
    one.write_text("fictional-one\n"); other.write_text("fictional-other"); out.write_text("fictional-outbound")
    rows=[{"user_id":"owner","account_ref":"telegram:one","token_file":str(one)},{"user_id":"other","account_ref":"telegram:other","token_file":str(other)}]
    registry=SimpleNamespace(registrations={("owner","telegram:out"):[SimpleNamespace(_token_file=str(out),_token=None)]})
    store=SimpleNamespace(authenticate_token=lambda token:object() if token=="fictional-user" else None)
    register=lambda:inbound.registrations(json.dumps(rows),"fictional-service",registry,store)
    entries=register()
    assert inbound.authenticate(entries,"Bearer fictional-one")==[rows[0]]
    assert inbound.authenticate(entries,"Bearer fictional-other")==[rows[1]]
    assert inbound.authenticate(entries,"Bearer fictional-outbound")==[]
    for token in ("fictional-other","fictional-outbound","fictional-user","fictional-service","two words"):
        one.write_text(token)
        with pytest.raises(ValueError):register()
    one.write_text("fictional-new")
    assert inbound.authenticate(entries,"Bearer fictional-one")==[]
    assert inbound.authenticate(entries,"Bearer fictional-new")==[rows[0]]
    source=ROOT/"rust/userio-read-store/src/configured_telegram_inbound_source.rs"
    assert source.is_file()
    assert "authenticate_passive_telegram" in source.read_text()
