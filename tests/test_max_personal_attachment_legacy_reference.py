"""Actual MAX legacy envelope and inbox normalization contract, synthetic only."""
import json
from pathlib import Path
from universal_userio.max_ingress import message_envelope
from universal_userio.adapters import inbox_message_from_envelope

FIXTURE=Path(__file__).resolve().parents[1]/"rust/userio-max-adapter/tests/fixtures/max_personal_attachment_legacy.json"

def test_legacy_max_attachment_display_id_precedence_and_no_tokens():
    case=json.loads(FIXTURE.read_text())
    for raw, expected in zip(case["raw_rows"],case["expected"]):
        env=message_envelope(raw,chat_id=str(case["peer"]),own_id="77",kind="group")
        message=inbox_message_from_envelope(env,received_at=5.0)
        assert len(message.attachments)==len(expected)
        for i,(att,want) in enumerate(zip(message.attachments,expected)):
            assert att["idx"]==i
            assert att["provider_ref"]=={"chat_id":"-9","message_id":str(raw["id"])}
            assert {"kind":att["kind"],"filename":att.get("filename") or None,
                    "content_type":att.get("content_type") or None,"size":att.get("size"),
                    "attachment_id":str(att["attachment_id"]) if att.get("attachment_id") else None,
                    "src":att.get("src")}==want
            assert "token" not in att and "fictional-token" not in str(att)
        assert message.body==raw["text"]
