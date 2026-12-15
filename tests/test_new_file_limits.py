import json
import os
from pathlib import Path
import subprocess
import tempfile
import unittest

CHECK = Path(__file__).resolve().parents[1] / 'scripts/check_new_files.py'


class NewFileLimitsTest(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.repo = Path(self.tmp.name)
        self.git('init', '-q')
        self.git('config', 'user.email', 'test@example.invalid')
        self.git('config', 'user.name', 'Test')
        self.write('existing.txt', 700)
        self.git('add', '.')
        self.git('commit', '-qm', 'base')
        self.base = self.git('rev-parse', 'HEAD').strip()

    def git(self, *args):
        return subprocess.check_output(['git', *args], cwd=self.repo, text=True)

    def write(self, name, lines, newline=True):
        (self.repo / name).write_bytes((b'x\n' * lines).rstrip(b'\n') if not newline else b'x\n' * lines)

    def commit(self):
        self.git('add', '-A')
        self.git('commit', '-qm', 'change')
        return self.git('rev-parse', 'HEAD').strip()

    def check(self, event):
        payload = self.repo / 'event.json'
        payload.write_text(json.dumps(event))
        env = dict(os.environ, GITHUB_EVENT_PATH=str(payload))
        return subprocess.run(['python3', str(CHECK)], cwd=self.repo, env=env, text=True, capture_output=True)

    def test_push_boundaries_rename_binary_and_spaces(self):
        self.git('mv', 'existing.txt', 'renamed.txt')
        self.write('400.txt', 400)
        self.write('401 with space.txt', 401, False)
        self.write('600.txt', 600)
        (self.repo / 'binary').write_bytes(b'\0' + b'x\n' * 700)
        head = self.commit()
        result = self.check({'before': self.base, 'after': head})
        self.assertEqual(result.returncode, 0, result.stderr + result.stdout)
        self.assertIn('401 with space.txt', result.stdout)
        self.assertIn('401', result.stdout)
        self.assertIn('600.txt', result.stdout)
        self.assertNotIn('400.txt', result.stdout)
        self.assertNotIn('renamed.txt', result.stdout)
        self.assertNotIn('binary', result.stdout)
        self.write('601.txt', 601, False)
        head = self.commit()
        result = self.check({'before': self.base, 'after': head})
        self.assertNotEqual(result.returncode, 0)
        self.assertIn('601.txt', result.stdout)
        self.assertIn('601', result.stdout)

    def test_pull_request_uses_merge_base(self):
        self.write('new.txt', 601)
        head = self.commit()
        self.git('checkout', '-q', '--detach', self.base)
        self.write('base-only.txt', 700)
        base = self.commit()
        result = self.check({'pull_request': {'base': {'sha': base}, 'head': {'sha': head}}})
        self.assertNotEqual(result.returncode, 0)
        self.assertIn('new.txt', result.stdout)
        self.assertNotIn('base-only.txt', result.stdout)

    def test_complexity_is_advisory(self):
        (self.repo / 'complex.py').write_text('def f(x):\n' + ''.join(f'    if x == {i}: pass\n' for i in range(16)))
        head = self.commit()
        result = self.check({'before': self.base, 'after': head})
        self.assertEqual(result.returncode, 0, result.stderr + result.stdout)
        self.assertIn('complex.py', result.stdout)
        self.assertIn('complexity', result.stdout.lower())

    def test_new_branch_push_checks_all_added_files(self):
        head = self.git('rev-parse', 'HEAD').strip()
        result = self.check({'before': '0' * 40, 'after': head})
        self.assertNotEqual(result.returncode, 0)
        self.assertIn('existing.txt', result.stdout)

    def test_modified_existing_file_is_not_checked(self):
        self.write('existing.txt', 900)
        head = self.commit()
        result = self.check({'before': self.base, 'after': head})
        self.assertEqual(result.returncode, 0, result.stderr + result.stdout)
        self.assertNotIn('existing.txt', result.stdout)

    def test_invalid_event_ref_fails_without_executing_git_option(self):
        head = self.git('rev-parse', 'HEAD').strip()
        result = self.check({'before': '--help', 'after': head})
        self.assertNotEqual(result.returncode, 0)
        self.assertIn('invalid event SHA', result.stderr)

    def test_path_cannot_forge_github_annotation(self):
        self.write('bad\n::error::forged.txt', 401)
        head = self.commit()
        result = self.check({'before': self.base, 'after': head})
        self.assertEqual(result.returncode, 0, result.stderr + result.stdout)
        self.assertNotIn('\n::error::forged', result.stdout)
        self.assertIn('%0A', result.stdout)


if __name__ == '__main__':
    unittest.main()
