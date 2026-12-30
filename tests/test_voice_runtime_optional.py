from universal_userio.voice_runtime import voice_runtime_plan


def test_base_environment_starts_no_voice_workers():
    plan = voice_runtime_plan({})
    assert plan.matrix_inbound is False
    assert plan.question_phone is False
    assert plan.telemost_recorder is False


def test_explicit_matrix_accounts_enable_only_matrix_voice_worker():
    plan = voice_runtime_plan({"USERIO_MATRIX_INBOUND_ACCOUNTS": "matrix:one"})
    assert plan.matrix_inbound is True
    assert plan.question_phone is False
    assert plan.telemost_recorder is False


def test_question_phone_requires_complete_pinned_configuration():
    env = {
        "USERIO_QUESTION_PHONE_ENABLED": "1",
        "USERIO_QUESTION_PHONE_ACCOUNT": "phone:fixture",
        "USERIO_QUESTION_PHONE_TARGET_REF": "agentcall.owner",
        "USERIO_QUESTION_PHONE_ACTOR": "owner",
        "USERIO_QUESTION_PHONE_STORE_GENERATION": "generation-1",
    }
    plan = voice_runtime_plan(env)
    assert plan.question_phone is True


def test_explicit_telemost_recorder_enables_resume():
    assert voice_runtime_plan({"USERIO_TELEMOST_LOCAL": "1"}).telemost_recorder is True
    assert voice_runtime_plan({"USERIO_TELEMOST_SSH_HOST": "192.168.2.5"}).telemost_recorder is True
    assert voice_runtime_plan({"USERIO_TELEMOST_SSH_HOST": "untrusted.example"}).telemost_recorder is False
from universal_userio.voice_runtime import telemost_recorder_command


def test_shared_telemost_command_keeps_local_and_approved_ssh_selection():
    assert telemost_recorder_command({"USERIO_TELEMOST_LOCAL": "1"})[-2:] == [
        "-m", "universal_userio.telemost.client"
    ]
    ssh = telemost_recorder_command({"USERIO_TELEMOST_SSH_HOST": "192.168.2.5"})
    assert "roomhacker@192.168.2.5" in ssh
    assert telemost_recorder_command({"USERIO_TELEMOST_SSH_HOST": "untrusted.example"}) is None


def test_runtime_boundary_base_env_starts_no_workers():
    from universal_userio.runtime import start_optional_voice_workers

    assert start_optional_voice_workers(object(), {}) is None


def test_runtime_boundary_resumes_only_explicit_telemost(monkeypatch):
    import sys
    import types
    from universal_userio.runtime import start_optional_voice_workers

    resumed = []
    fake = types.ModuleType("universal_userio.telemost.meetings")
    fake.meetings_for = lambda service: types.SimpleNamespace(
        resume=lambda: resumed.append(service)
    )
    monkeypatch.setitem(sys.modules, "universal_userio.telemost.meetings", fake)

    service = object()
    assert start_optional_voice_workers(service, {"USERIO_TELEMOST_LOCAL": "1"}) is None
    assert resumed == [service]
