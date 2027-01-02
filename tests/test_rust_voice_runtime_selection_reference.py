"""Pure actual legacy optional voice selection, no voice startup or real config."""
from dataclasses import asdict
import json
from pathlib import Path

from universal_userio.telemost_recorder_config import APPROVED_SSH_HOSTS, recorder_mode
from universal_userio.voice_runtime import voice_runtime_plan
from universal_userio.question_call_core import config_from_env, config_ready

ROOT = Path(__file__).resolve().parents[1]
FIXTURE = ROOT / "rust/userio-native-server/tests/fixtures/voice_runtime_selection.json"
EXISTING = ROOT / "rust/userio-read-store/tests/fixtures/core_read_dependency_plan.json"


def reference():
    hosts = sorted(APPROVED_SSH_HOSTS)
    existing = json.loads(EXISTING.read_text())["voice_cases"]
    environments = [variant["environment"] for variant in existing]
    environments += [
        {"USERIO_MATRIX_INBOUND_ACCOUNTS":" , \t,\u001c, "},
        {"USERIO_MATRIX_INBOUND_ACCOUNTS":" , fixture, "},
        {"USERIO_QUESTION_PHONE_ENABLED":" 1\t"},
        {"USERIO_QUESTION_PHONE_ENABLED":"0", "USERIO_QUESTION_PHONE_ACCOUNT":"fixture",
         "USERIO_QUESTION_PHONE_TARGET_REF":"fixture","USERIO_QUESTION_PHONE_ACTOR":"fixture",
         "USERIO_QUESTION_PHONE_STORE_GENERATION":"fixture"},
        {"USERIO_QUESTION_PHONE_ENABLED":"true"},
        {"USERIO_QUESTION_PHONE_ENABLED":"1"},
        {"USERIO_TELEMOST_LOCAL":" 1"},
        {"USERIO_TELEMOST_LOCAL":"1\n"},
        {"USERIO_TELEMOST_SSH_HOST":hosts[0]},
        {"USERIO_TELEMOST_SSH_HOST":hosts[-1]},
        {"USERIO_TELEMOST_SSH_HOST":" "+hosts[0]},
        {"USERIO_TELEMOST_SSH_HOST":hosts[-1]+"\t"},
        {"USERIO_TELEMOST_LOCAL":"1","USERIO_TELEMOST_SSH_HOST":hosts[0]},
        {"USERIO_TELEMOST_LOCAL":" 1","USERIO_TELEMOST_SSH_HOST":hosts[-1]},
        {"USERIO_TELEMOST_SSH_HOST":"unconfigured.invalid"},
    ]
    cases = []
    for env in environments:
        expected = asdict(voice_runtime_plan(env))
        assert not config_ready(config_from_env(env)) or env["USERIO_QUESTION_PHONE_ENABLED"].strip() == "1"
        assert expected["question_phone"] is config_ready(config_from_env(env))
        assert expected["question_phone_drain"] is (env.get("USERIO_QUESTION_PHONE_ENABLED","").strip() == "1")
        # The existing native selection fixture describes drain intent, not call readiness.
        expected["question_phone"] = expected.pop("question_phone_drain")
        # Only the four exact selection values are needed in the native fixture.
        supplied = {k:v for k,v in env.items() if k in {
            "USERIO_MATRIX_INBOUND_ACCOUNTS","USERIO_QUESTION_PHONE_ENABLED",
            "USERIO_TELEMOST_LOCAL","USERIO_TELEMOST_SSH_HOST",
        }}
        cases.append({"environment":supplied,"expected":expected,"recorder_mode":recorder_mode(env)})
    return cases


def test_exact_legacy_optional_worker_selection():
    assert reference() == json.loads(FIXTURE.read_text())


def test_question_phone_drain_does_not_make_call_ready():
    enabled = {"USERIO_QUESTION_PHONE_ENABLED": "1"}
    plan = voice_runtime_plan(enabled)
    assert plan.question_phone_drain and not plan.question_phone
    ready = voice_runtime_plan({**enabled, **{
        "USERIO_QUESTION_PHONE_" + key: "fictional"
        for key in ("ACCOUNT", "TARGET_REF", "ACTOR", "STORE_GENERATION")
    }})
    assert ready.question_phone_drain and ready.question_phone
