"""Exact reviewed Dockerfile target selection, no Docker or provider access."""
import hashlib
from pathlib import Path
import subprocess
from tempfile import TemporaryDirectory
import unittest

from tools.select_image_targets import ALL, REVIEWED, affected, choose

ROOT = Path(__file__).resolve().parents[1]


class ImageTargetSelector(unittest.TestCase):
    def test_reviewed_build_context(self):
        for file, digest in REVIEWED.items():
            self.assertEqual(hashlib.sha256((ROOT / file).read_bytes()).hexdigest(), digest)
        dockerfile = (ROOT / "Dockerfile").read_text()
        self.assertIn("FROM backend AS voice", dockerfile)
        self.assertIn("COPY src /opt/universal-userio/src", dockerfile)
        self.assertIn("COPY scripts /opt/universal-userio/scripts", dockerfile)
        self.assertIn("COPY src/universal_userio/static /usr/share/nginx/html", dockerfile)
        self.assertIn("COPY rust/userio-core/tests/fixtures/unicode-15.0.0 /build/rust/userio-core/tests/fixtures/unicode-15.0.0", dockerfile)
        self.assertEqual(dockerfile.count("COPY --from=native-core-wheel /out/userio-wheel/ /tmp/userio-wheel/"), 2)

    def test_proven_paths(self):
        for path, expected in [
            ("rust/userio-core/src/lib.rs", ("backend", "voice", "portable-voice", "native-server")),
            ("rust/userio-core-python/Cargo.lock", ("backend", "voice", "portable-voice")),
            ("rust/userio-core/tests/fixtures/unicode-15.0.0/CaseFolding.txt", ("backend", "voice", "portable-voice", "native-server")),
            ("rust/userio-core/tests/fixtures/read_contract_v1.json", ()),
            ("setup.cfg", ("backend", "voice", "portable-voice")),
            ("MANIFEST.in", ("backend", "voice", "portable-voice")),
            ("scripts/check_installed_native_core.py", ("backend", "voice", "portable-voice")),
            ("src/universal_userio/store.py", ("backend", "voice", "portable-voice")),
            ("src/universal_userio/static/index.html", ("backend", "voice", "frontend", "portable-voice", "native-server")),
            ("rust/userio-native-server/src/main.rs", ("backend", "voice", "native-server")),
            ("rust/userio-mcp-facade/src/bin/userio-mcp-facade.rs", ("backend", "voice")),
            ("rust/userio-mcp-facade/Cargo.lock", ("backend", "voice")),
            ("rust/userio-mcp-facade/tests/mcp_facade.rs", ()),
            ("deploy/containers/frontend.conf", ("frontend",)),
            ("deploy/containers/requirements-voice.txt", ("voice",)),
            ("deploy/containers/requirements-portable-voice.txt", ("portable-voice",)),
            ("deploy/containers/requirements.txt", ("backend", "voice", "portable-voice")),
            ("connectors/telegram-grammers/src/main.rs", ("backend", "voice", "native-server")),
            ("scripts/voice_container.py", ("portable-voice",)),
            ("tests/test_nothing.py", ()),
            ("tests/public_image_smoke.sh", ALL),
            ("new-unreviewed/file", ALL),
        ]:
            with self.subTest(path=path):
                self.assertEqual(affected(path), expected)

    def test_actual_git_and_fail_open(self):
        with TemporaryDirectory() as tmp:
            repo = Path(tmp)
            def git(*args):
                return subprocess.check_output(["git", "-C", str(repo), *args], stderr=subprocess.DEVNULL).decode().strip()
            def write(path, value):
                file = repo / path
                file.parent.mkdir(parents=True, exist_ok=True)
                file.write_bytes(value)
            def commit():
                git("add", "-A")
                git("-c", "user.name=Fixture", "-c", "user.email=fixture@example.invalid",
                    "commit", "-qm", "fixture")
                return git("rev-parse", "HEAD")
            git("init", "-q", "-b", "main")
            for path in REVIEWED:
                write(path, (ROOT / path).read_bytes())
            write("rust/userio-core/src/lib.rs", b"old")
            base = commit()
            write("rust/userio-core/src/lib.rs", b"new")
            head = commit()
            env = {"BASE": base, "GITHUB_SHA": head, "GITHUB_EVENT_NAME": "pull_request"}
            self.assertEqual(choose(repo, env), (("backend", "voice", "portable-voice", "native-server"), "reviewed_pr_inputs"))
            self.assertEqual(choose(repo, dict(env, GITHUB_EVENT_NAME="push"))[0], ALL)
            self.assertEqual(choose(repo, dict(env, GITHUB_EVENT_NAME="workflow_dispatch"))[0], ALL)
            self.assertEqual(choose(repo, dict(env, BASE="missing"))[0], ALL)
            self.assertEqual(choose(repo, dict(env, GITHUB_SHA=base))[0], ALL)
            # The wheel dataset is a build input, not a reference-only fixture.
            write("rust/userio-core/tests/fixtures/unicode-15.0.0/CaseFolding.txt", b"fixture")
            dataset_head = commit()
            self.assertEqual(choose(repo, dict(env, BASE=head, GITHUB_SHA=dataset_head)),
                             (("backend", "voice", "portable-voice", "native-server"), "reviewed_pr_inputs"))
            head = dataset_head
            # The selected Yandex adapter is a reviewed build input; ignoring
            # its generated target directory does not exclude its source.
            write("rust/userio-yandex-adapter/src/lib.rs", b"fixture")
            yandex_head = commit()
            self.assertEqual(choose(repo, dict(env, BASE=head, GITHUB_SHA=yandex_head)),
                             (("backend", "voice", "native-server"), "reviewed_pr_inputs"))
            # A different ignore rule can exclude source; preserve fail-open
            # behavior for any further unreviewed .dockerignore change.
            write(".dockerignore", (ROOT / ".dockerignore").read_bytes() + b"\nrust/userio-yandex-adapter/src\n")
            ignored = commit()
            self.assertEqual(choose(repo, dict(env, BASE=yandex_head, GITHUB_SHA=ignored)),
                             (ALL, "unreviewed_build_context"))
            write(".dockerignore", (ROOT / ".dockerignore").read_bytes())
            head = commit()
            # Rename across domains must include both deleted and new paths.
            git("mv", "rust/userio-core/src/lib.rs", "frontend.conf")  # unknown destination
            renamed = commit()
            self.assertEqual(choose(repo, dict(env, BASE=head, GITHUB_SHA=renamed))[0], ALL)
            write("Dockerfile", (ROOT / "Dockerfile").read_bytes() + b"\n# drift\n")
            drift = commit()
            self.assertEqual(choose(repo, dict(env, BASE=renamed, GITHUB_SHA=drift)),
                             (ALL, "unreviewed_build_context"))
