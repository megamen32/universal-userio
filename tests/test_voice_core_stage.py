"""Public source core is buildable independently; private assembly remains private."""
from pathlib import Path
import unittest


def dockerfile_stages():
    path = Path(__file__).resolve().parents[1] / "Dockerfile"
    result = {}
    current = None
    for line in path.read_text().splitlines():
        if line.startswith("FROM "):
            parts = line.split()
            if len(parts) == 4 and parts[2] == "AS":
                current = parts[3]
                result[current] = (parts[1], [])
            else:
                current = None
        elif current:
            result[current][1].append(line)
    return {name: (base, chr(10).join(lines)) for name, (base, lines) in result.items()}


class PortableVoiceCoreStage(unittest.TestCase):
    def test_public_core_has_only_tracked_source_and_no_deployable_identity(self):
        stages = dockerfile_stages()
        self.assertIn("portable-voice-core", stages)
        base, core = stages["portable-voice-core"]
        self.assertEqual(base, "python:3.12-slim")
        for expected in (
            "COPY deploy/containers/requirements.txt deploy/containers/requirements-portable-voice.txt",
            "COPY pyproject.toml", "COPY src", "COPY scripts",
            "pip install --no-deps --no-cache-dir .",
            "ln -s /usr/local /opt/universal-userio/.venv",
            "import agentcall_realtime_bridge", "pip check",
            'LABEL com.userio.portable-voice-core="1"',
        ):
            self.assertIn(expected, core)
        for forbidden in (
            "deploy/containers/external/", "portable-release.json",
            'com.userio.portable-voice="1"', "import agentcall_secretary_voice",
            'CMD ["serve"]', "ghcr.io/megamen32/",
        ):
            self.assertNotIn(forbidden, core)

    def test_private_and_legacy_use_the_same_isolated_cli_loader(self):
        stages = dockerfile_stages()
        project = Path(__file__).resolve().parents[1]
        wrapper = (project / "deploy/containers/asterisk-cli.sh").read_text()
        self.assertIn("exec /opt/userio-migration-deps/asterisk-libs/ld-linux-x86-64.so.2", wrapper)
        self.assertIn("--inhibit-cache --library-path /opt/userio-migration-deps/asterisk-libs", wrapper)
        self.assertIn('/opt/userio-migration-deps/asterisk "$@"', wrapper)
        self.assertNotIn("LD_LIBRARY_PATH=", wrapper)
        for name in ("backend", "portable-voice"):
            stage = stages[name][1]
            self.assertIn("COPY --chmod=0755 deploy/containers/asterisk-cli.sh /usr/sbin/asterisk", stage)
            self.assertIn("/opt/userio-migration-deps/asterisk-libs/ld-linux-x86-64.so.2", stage)
            self.assertNotIn("LD_LIBRARY_PATH=", stage)

    def test_final_private_assembly_retains_runtime_contract(self):
        stages = dockerfile_stages()
        base, final = stages["portable-voice"]
        self.assertEqual(base, "portable-voice-core")
        for required in (
            'LABEL com.userio.portable-voice="1"',
            "COPY deploy/containers/external/agentcall_secretary_voice.py",
            "COPY deploy/containers/external/asterisk ",
            "COPY deploy/containers/external/asterisk-libs",
            "COPY deploy/containers/portable-release.json",
            "/usr/sbin/asterisk -V",
            "import agentcall_secretary_voice",
            'ENTRYPOINT ["python", "/opt/universal-userio/scripts/voice_container.py"]',
            'CMD ["serve"]',
        ):
            self.assertIn(required, final)
        self.assertNotIn("apt-get update", final)
        self.assertNotIn("pip install --no-deps", final)
        for body in (stages["portable-voice-core"][1], final):
            lines = body.splitlines()
            for previous, line in zip(lines, lines[1:]):
                if line.lstrip().startswith(("&& ", "-exec ")):
                    self.assertTrue(previous.endswith(chr(92)), line)
