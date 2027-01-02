"""Offline regression fixtures for the extracted voice bridge."""
from __future__ import annotations

import ast
from dataclasses import dataclass
import importlib.util
from pathlib import Path
import subprocess
import sys
import tempfile
from types import SimpleNamespace
import unittest

ROOT = Path(__file__).resolve().parents[1]
VOICE = ROOT / "src/universal_userio/voice"
AUDIO_SOURCES = (
    "rust/userio-core/src/voice_audio.rs",
    "rust/userio-core-python/src/voice_audio.rs",
)


class ModularizationRegressions(unittest.TestCase):
    def test_recovery_hash_paths_match_the_pinned_audio_file_revision(self):
        spec = importlib.util.spec_from_file_location(
            "release_fixture", ROOT / "scripts/container_release.py"
        )
        release = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(release)

        with tempfile.TemporaryDirectory() as directory:
            release.ROOT = repository = Path(directory)

            def git(*args):
                return subprocess.check_output(
                    ["git", "-C", str(repository), *args], text=True
                ).strip()

            git("init", "-q")
            git("config", "user.email", "fixture@example.invalid")
            git("config", "user.name", "Fixture")

            def commit(files):
                for relative in files:
                    file = repository / relative
                    file.parent.mkdir(parents=True, exist_ok=True)
                    file.write_text("fixture")
                git("add", ".")
                git("commit", "-qm", "fixture")
                return git("rev-parse", "HEAD")

            old = commit([release.NATIVE_CORE_PACKAGING_MARKER])
            new = commit(AUDIO_SOURCES)
            old_paths = release.backend_recovery_hash_paths(old, {})
            new_paths = release.backend_recovery_hash_paths(new, {})
            self.assertIn(release.NATIVE_CORE_PACKAGING_MARKER, old_paths)
            self.assertNotIn(AUDIO_SOURCES[0], old_paths)
            self.assertNotIn(AUDIO_SOURCES[1], old_paths)
            for relative in AUDIO_SOURCES:
                self.assertEqual(new_paths.count(relative), 1)
                self.assertEqual(git("show", f"{new}:{relative}"), "fixture")

    def test_manual_caller_replaces_configuration_without_bridge_export(self):
        # Execute only the configuration expression, never the manual caller,
        # its environment, its persistent files, or its Matrix transport.
        path = ROOT / "tests/manual/matrix_rtc_ai_caller.py"
        source = ast.parse(path.read_text())
        imports = [
            node for node in source.body
            if isinstance(node, ast.ImportFrom) and node.module == "dataclasses"
        ]
        statement = next(
            node for node in ast.walk(source)
            if isinstance(node, ast.Assign)
            and isinstance(node.value, ast.Call)
            and {"idle_timeout_seconds", "speech_speed"}
            <= {kw.arg for kw in node.value.keywords}
        )

        @dataclass(frozen=True)
        class Config:
            idle_timeout_seconds: float = 25
            speech_speed: float = 1.5

        config = Config()
        scope = {
            "config": config,
            "voice": SimpleNamespace(),
            "CALLER_IDLE_TIMEOUT_SECONDS": 150.0,
        }
        exec(compile(ast.Module(body=[*imports, statement], type_ignores=[]),
                     str(path), "exec"), scope)
        self.assertEqual(scope["config"], Config(150.0, 1.0))
        self.assertEqual(config, Config())

    def test_clean_process_speech_http_and_mock_model_roundtrip(self):
        # Network is denied even if the fake urlopen is accidentally bypassed.
        # The standalone bridge layout must not depend on prior imports.
        script = """
import sys
import json
from types import SimpleNamespace

def deny_network(event, args):
    if event.startswith("socket."):
        raise AssertionError("real socket operation")
sys.addaudithook(deny_network)
sys.path.insert(0, sys.argv[1])
from agentcall_bridge import speech_http
import urllib
assert hasattr(urllib, "request"), "fresh speech_http did not import urllib.request"
calls = []
class Reply:
    headers = {"Content-Type": "application/json"}
    def __enter__(self):
        return self
    def __exit__(self, *exc):
        return False
    def read(self, *args):
        return b'{"message":{"content":"fixture reply"}}'
def fake_open(request, *, timeout):
    calls.append((request.full_url, json.loads(request.data), timeout))
    return Reply()
urllib.request.urlopen = fake_open
from agentcall_bridge.speech_pipeline import LocalSpeechPipeline
config = SimpleNamespace(
    system_prompt="fixture", llm_provider="ollama",
    llm_model="fixture", llm_url="http://fixture.invalid/api/chat",
    llm_api_key="", request_timeout=1,
)
pipeline = LocalSpeechPipeline(config)
pipeline.warm()
assert pipeline.reply("fixture question") == "fixture reply"
assert [call[0] for call in calls] == [
    "http://fixture.invalid/api/generate", "http://fixture.invalid/api/chat",
]
assert calls[0][1]["prompt"] == ""
assert calls[1][1]["messages"][-1]["content"] == "fixture question"
assert all(call[2] == 1 for call in calls)
"""
        result = subprocess.run(
            [sys.executable, "-I", "-S", "-c", script, str(VOICE)],
            check=False, capture_output=True, text=True,
        )
        self.assertEqual(result.returncode, 0, result.stderr)

    def test_clean_process_dot_import_preserves_shared_pcm_and_dependency_errors(self):
        # Exercise only imports. The flat deployment ships the voice directory
        # without the package root; no phone, transport, or native calls run.
        script = """
import sys
import types
from pathlib import Path

def deny_external_effects(event, args):
    if event.startswith("socket.") or event in {"subprocess.Popen", "os.system"}:
        raise AssertionError("real external effect")
sys.addaudithook(deny_external_effects)
voice = Path(sys.argv[1])
sys.path.insert(0, str(voice))
mode = sys.argv[2]

if mode == "missing-inner-dependency":
    class MissingDependency:
        def find_spec(self, fullname, path=None, target=None):
            if fullname == "universal_userio":
                raise ModuleNotFoundError(name="synthetic_pcm_dependency")
    sys.meta_path.insert(0, MissingDependency())
    try:
        import agentcall_dot
    except ModuleNotFoundError as exc:
        assert exc.name == "synthetic_pcm_dependency", exc.name
    else:
        raise AssertionError("an internal missing dependency was hidden")
else:
    if mode == "package":
        # Load the actual PCM module without initializing unrelated UserIO
        # services: these namespace shells stand in for the installed package.
        for name, directory in (
            ("universal_userio", voice.parent),
            ("universal_userio.voice", voice),
        ):
            package = types.ModuleType(name)
            package.__path__ = [str(directory)]
            sys.modules[name] = package
        from universal_userio.voice.agentcall_bridge import pcm
    else:
        if mode == "partial-package":
            # A stale installed package exists, but has no voice subpackage.
            package = types.ModuleType("universal_userio")
            package.__path__ = []
            sys.modules["universal_userio"] = package
        from agentcall_bridge import pcm
    import agentcall_dot
    assert agentcall_dot.pcm16_levels is pcm.pcm16_levels
    assert agentcall_dot.resample_pcm16 is pcm.resample_pcm16
    if mode == "package":
        assert "agentcall_bridge.pcm" not in sys.modules
"""
        for mode in ("standalone", "partial-package", "package", "missing-inner-dependency"):
            with self.subTest(mode=mode), tempfile.TemporaryDirectory() as directory:
                result = subprocess.run(
                    [sys.executable, "-I", "-S", "-B", "-c", script, str(VOICE), mode],
                    cwd=directory, check=False, capture_output=True, text=True,
                    timeout=10,
                )
                self.assertEqual(result.returncode, 0, result.stderr)

    def test_direct_urllib_users_explicitly_import_request(self):
        # Do not let import order accidentally hide a direct dependency.
        for name in ("speech_http", "provider", "speech_pipeline"):
            with self.subTest(module=name):
                source = ast.parse((VOICE / "agentcall_bridge" / f"{name}.py").read_text())
                imported = {
                    alias.name for node in source.body
                    if isinstance(node, ast.Import) for alias in node.names
                }
                self.assertIn("urllib.request", imported)


if __name__ == "__main__":
    unittest.main()
