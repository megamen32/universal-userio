"""Synthetic, offline Git fixtures for the public-core source archive."""

import io
import os
from pathlib import Path
import subprocess
import sys
import tarfile
import tempfile
import unittest


HELPER = Path(__file__).resolve().parents[1] / "scripts" / "portable_voice_source.py"


class PortableVoiceSourceTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory(prefix="userio-source-fixture-")
        self.addCleanup(self.temp.cleanup)
        self.repo = Path(self.temp.name)
        self.env = {
            "PATH": os.environ["PATH"],
            "LANG": "C",
            "GIT_CONFIG_NOSYSTEM": "1",
            "GIT_CONFIG_GLOBAL": os.devnull,
            "GIT_TERMINAL_PROMPT": "0",
        }
        self.git("init", "-q")
        (self.repo / "Dockerfile").write_text("FROM scratch AS portable-voice-core\n")
        (self.repo / ".dockerignore").write_text("ignored.tmp\n")
        (self.repo / ".gitignore").write_text("ignored.tmp\n")
        (self.repo / "source.txt").write_text("tracked fixture\n")
        self.commit()

    def git(self, *args):
        return subprocess.check_output(
            ["git", "-c", "user.name=Fixture", "-c", "user.email=fixture@example.invalid",
             "-c", "core.hooksPath=/dev/null", *args],
            cwd=self.repo, env=self.env, stderr=subprocess.PIPE,
        )

    def commit(self):
        self.git("add", "-A")
        self.git("commit", "-qm", "synthetic fixture")
        self.sha = self.git("rev-parse", "HEAD").decode().strip()

    def run_helper(self, sha=None, cwd=None):
        return subprocess.run(
            [sys.executable, str(HELPER), "--sha", sha or self.sha],
            cwd=cwd or self.repo, env=self.env, capture_output=True, check=False,
        )

    def assert_refused(self, result, detail):
        self.assertNotEqual(result.returncode, 0)
        self.assertEqual(result.stdout, b"")
        self.assertIn(detail, result.stderr.decode())

    def test_generated_private_inputs_in_tracked_archive_are_refused(self):
        external = self.repo / 'deploy/containers/external'
        external.mkdir(parents=True)
        (external / 'synthetic.bin').write_bytes(b'not a real artifact')
        self.commit()
        self.assert_refused(self.run_helper(), 'generated/private input')

    def test_exact_archive_is_repeatable_and_excludes_ignored_files(self):
        (self.repo / "ignored.tmp").write_text("not tracked\n")
        one = self.run_helper()
        two = self.run_helper()
        self.assertEqual(one.returncode, 0, one.stderr.decode())
        self.assertEqual(two.returncode, 0, two.stderr.decode())
        self.assertEqual(one.stdout, two.stdout)
        with tarfile.open(fileobj=io.BytesIO(one.stdout)) as archive:
            self.assertIn("Dockerfile", archive.getnames())
            self.assertIn(".dockerignore", archive.getnames())
            self.assertNotIn("ignored.tmp", archive.getnames())
            self.assertFalse(any(name == ".git" or name.startswith(".git/") for name in archive.getnames()))
            self.assertEqual(archive.extractfile("source.txt").read(), b"tracked fixture\n")

    def test_dirty_tracked_file_is_refused_before_archive(self):
        (self.repo / "source.txt").write_text("working copy change\n")
        self.assert_refused(self.run_helper(), "checkout is not clean")

    def test_untracked_file_is_refused_before_archive(self):
        (self.repo / "local-note.txt").write_text("untracked fixture\n")
        self.assert_refused(self.run_helper(), "checkout is not clean")

    def test_wrong_or_abbreviated_sha_is_refused(self):
        self.assert_refused(self.run_helper("0" * 40), "HEAD does not match")
        self.assert_refused(self.run_helper(self.sha[:12]), "full commit SHA")

    def test_hidden_index_entries_are_not_a_clean_checkout(self):
        self.git("update-index", "--assume-unchanged", "source.txt")
        (self.repo / "source.txt").write_text("hidden local change\n")
        self.assert_refused(self.run_helper(), "hidden index entries")

    def test_missing_or_export_ignored_dockerfile_is_refused(self):
        (self.repo / ".gitattributes").write_text("Dockerfile export-ignore\n")
        self.commit()
        self.assert_refused(self.run_helper(), "required archive file")
        self.git("rm", "Dockerfile")
        self.commit()
        self.assert_refused(self.run_helper(), "required archive file")

    def test_nested_checkout_path_is_refused(self):
        nested = self.repo / "nested"
        nested.mkdir()
        self.assert_refused(self.run_helper(cwd=nested), "repository root")


if __name__ == "__main__":
    unittest.main()
