"""Source-reference acceptance: the core read path is not a voice dependency.

No production configuration, real account, external provider, live token, or
native readiness claim. The child uses the established Python reference mode
and the existing authenticated loopback HTTP handler, not a bypass.
"""
from pathlib import Path
import os
import subprocess
import sys


def test_core_serves_existing_read_route_without_voice_workers(tmp_path):
    # The source-only reference suite can run on Python 3.10. This acceptance
    # deliberately does not replace the mandatory Fast Agent constructor with
    # a fake. A runtime-equipped lane must run it, not mistake a skip for proof.
    from importlib.metadata import PackageNotFoundError, version

    try:
        fast_agent = version("fast-agent-mcp")
    except PackageNotFoundError:
        fast_agent = None
    if sys.version_info < (3, 12) or fast_agent != "0.10.43":
        import pytest

        pytest.skip("runtime acceptance needs Python 3.12+ and Fast Agent 0.10.43")
    root = Path(__file__).resolve().parents[1]
    result = subprocess.run(
        [sys.executable, str(Path(__file__).resolve()), "--fixture"],
        cwd=tmp_path,
        env={
            "HOME": str(tmp_path),
            "XDG_CONFIG_HOME": str(tmp_path / "config"),
            "PATH": os.defpath,
            "PYTHONPATH": str(root / "src"),
            "PYTHONDONTWRITEBYTECODE": "1",
            "USERIO_CORE_READ_VALIDATION": "python",
            "USERIO_DB_PATH": str(tmp_path / "fixture.sqlite3"),
            "USERIO_RELEASE_FILE": str(tmp_path / "absent-release"),
            "USERIO_OWNER_SEED_FILE": str(tmp_path / "absent-owner"),
            "USERIO_API_TOKEN": "fixture-local-read-token",
            "USERIO_AI_ENDPOINT": "http://127.0.0.1:1",
            "USERIO_AI_TOKEN": "fixture-unused-ai",
            "USERIO_AI_MODEL": "fixture",
            "USERIO_HOST": "127.0.0.1",
            "USERIO_PORT": "0",
        },
        capture_output=True,
        text=True,
        timeout=20,
        check=False,
    )
    assert result.returncode == 0, result.stderr[-2500:]
    assert "fixture core authenticated read passed" in result.stdout


def fixture():
    # A fresh child ensures a cached module from another test cannot disguise
    # a dependency on an unavailable voice engine or optional voice package.
    from importlib.abc import MetaPathFinder
    import http.client
    import json
    import threading

    forbidden = (
        "universal_userio.voice",
        "universal_userio.matrix_inbound_calls",
        "universal_userio.question_phone_gateway",
        "universal_userio.telemost",
        "livekit",
        "aiortc",
        "nio",
    )
    attempts = []

    class NoVoice(MetaPathFinder):
        def find_spec(self, fullname, path=None, target=None):
            if any(fullname == mod or fullname.startswith(mod + ".") for mod in forbidden):
                attempts.append(fullname)
                raise ModuleNotFoundError("optional voice dependency unavailable in fixture")
            return None

    sys.meta_path.insert(0, NoVoice())

    # Permit the one fixture listener and its own read requests only. Even if
    # a worker swallows an exception, attempted provider I/O fails the test.
    local = set()

    def audit(event, args):
        if event == "socket.bind":
            address = args[1]
            permitted = address == ("127.0.0.1", 0)
        elif event == "socket.connect":
            address = args[1]
            permitted = isinstance(address, tuple) and address[:2] in local
        elif event == "socket.getaddrinfo":
            permitted = (args[0], args[1]) in local
        elif event in {"subprocess.Popen", "os.system"}:
            permitted = False
        else:
            return
        if not permitted:
            attempts.append(event)
            raise RuntimeError("external effect forbidden in fixture")

    sys.addaudithook(audit)

    from universal_userio import runtime
    from universal_userio.store import SQLiteUserIOStore
    from universal_userio.voice_runtime import voice_runtime_plan

    source = Path(__file__).resolve().parents[1] / "src"
    assert Path(runtime.__file__).resolve().is_relative_to(source)
    plan = voice_runtime_plan(os.environ)
    assert not (plan.matrix_inbound or plan.question_phone or plan.telemost_recorder)

    # Disabled synthetic account proves a stored read while remaining excluded
    # from any live connector polling. The credential reference is not real.
    store = SQLiteUserIOStore(os.environ["USERIO_DB_PATH"])
    store.register_account(
        account_id="telegram:fixture-core",
        provider="telegram",
        display_name="Core read fixture",
        can_read=True,
        can_reply=False,
        enabled=False,
        credential_ref="fixture-unused-reference",
        user_id=store.default_user_id,
    )
    store.close()

    errors = []

    class ProbeServer(runtime.ThreadingHTTPServer):
        def serve_forever(self, poll_interval=0.5):
            address = self.server_address
            assert address[0] == "127.0.0.1" and address[1] > 0
            local.add(address[:2])

            def get(token=None):
                connection = http.client.HTTPConnection(*address[:2], timeout=3)
                try:
                    headers = {"Authorization": f"Bearer {token}"} if token else {}
                    connection.request("GET", "/v1/accounts", headers=headers)
                    response = connection.getresponse()
                    return response.status, json.loads(response.read())
                finally:
                    connection.close()

            def probe():
                try:
                    # No new route or auth override; the original gate must
                    # reject unauthenticated access and admit a valid fixture.
                    assert get()[0] == 401
                    status, payload = get(os.environ["USERIO_API_TOKEN"])
                    assert status == 200
                    account = next(a for a in payload["accounts"]
                                   if a["id"] == "telegram:fixture-core")
                    assert account["display_name"] == "Core read fixture"
                    assert not account["enabled"]
                    assert "fixture-unused-reference" not in json.dumps(payload)
                except BaseException as error:
                    errors.append(error)
                finally:
                    self.shutdown()

            thread = threading.Thread(target=probe)
            thread.start()
            super().serve_forever(poll_interval=poll_interval)
            thread.join(timeout=4)
            assert not thread.is_alive()
            if errors:
                raise errors[0]

    # The only augmentation of the runtime is the fixture's loopback read
    # observer. Startup, the handler, store, optional worker plan, mandatory
    # workers and normal shutdown are the existing implementation.
    runtime.ThreadingHTTPServer = ProbeServer
    runtime.main()
    assert not attempts, attempts
    print("fixture core authenticated read passed")


if __name__ == "__main__":
    assert sys.argv[1:] == ["--fixture"]
    fixture()
