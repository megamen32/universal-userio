"""Prove which legacy metadata classes are independent of any binding fact.

All alternative binding classifications below are fictional; no credential
or account storage is accessed. A dependent class must remain unavailable.
"""
import json
from pathlib import Path

from test_rust_owner_account_classifier_reference import reference

ROOT = Path(__file__).resolve().parents[1]
FIXTURE = ROOT / "rust/userio-read-store/tests/fixtures/owner_account_public_facts.json"
KINDS = (
    "telegram_qr_account", "chatgpt_session", "himalaya", "connector", "sms_agent",
    "sms_native_default", "sms_native_other", "environment", "telemost", "other",
)


def public_variants(case):
    outputs = []
    for kind in KINDS:
        projected = reference({
            **case,
            "binding": kind,
            "alias": "synthetic-public-alias",
            "can_read": True,
            "can_reply": True,
            "caps": {"read": True, "send": True, "download": True},
            "read_only": False,
        })
        outputs.append({key: value for key, value in projected.items() if key != "capabilities"})
    return outputs


def test_native_owner_account_public_facts_reference():
    cases = json.loads(FIXTURE.read_text())
    for case in cases:
        variants = public_variants(case)
        assert len(variants) == len(KINDS)
        if case["expected"] is None:
            # At least two valid fictional binding facts alter the public
            # result. A guess from the account ID would not preserve parity.
            assert len({json.dumps(x, sort_keys=True) for x in variants}) > 1, case["id"]
        else:
            assert all(x == case["expected"] for x in variants), case["id"]


if __name__ == "__main__":
    test_native_owner_account_public_facts_reference()
    print("account public-fact independence reference PASS")
