"""The images must build from a public clone: no host files, no private registry."""
import hashlib
import importlib.util
import json
from pathlib import Path
import re
import subprocess

ROOT = Path(__file__).resolve().parents[1]


def load_voice_container():
    spec = importlib.util.spec_from_file_location('voice_container_public', ROOT / 'scripts/voice_container.py')
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


def copy_sources(dockerfile: str) -> list[str]:
    """Sources that COPY takes from the build context, without other stages."""
    joined = re.sub(r'\\\n\s*', ' ', dockerfile)
    sources = []
    for line in joined.splitlines():
        words = line.split()
        if not words or words[0] != 'COPY' or any(word.startswith('--from=') for word in words):
            continue
        sources += [word for word in words[1:-1] if not word.startswith('--')]
    return sources


def missing_from(tracked: set[str], source: str) -> bool:
    """A source that a public clone cannot provide.

    A wildcard may match nothing, but Docker still needs its directory.
    """
    if re.search(r'[*?\[]', source):
        source = source.rpartition('/')[0]
    prefix = source.rstrip('/') + '/'
    return source not in tracked and not any(name.startswith(prefix) for name in tracked)


def test_missing_from_knows_files_directories_and_optional_wildcards():
    tracked = {'src/a.py', 'pyproject.toml'}
    assert not missing_from(tracked, 'src')
    assert not missing_from(tracked, 'pyproject.toml')
    assert not missing_from(tracked, 'src/release.jso[n]')
    assert missing_from(tracked, 'deploy/release.jso[n]')
    assert missing_from(tracked, 'deploy/release.json')


def test_every_required_copy_source_is_in_the_public_repository():
    tracked = set(subprocess.check_output(['git', '-C', str(ROOT), 'ls-files'], text=True).splitlines())
    sources = copy_sources((ROOT / 'Dockerfile').read_text())
    assert sources
    assert [source for source in sources if missing_from(tracked, source)] == []


def test_no_stage_starts_from_a_private_image():
    dockerfile = (ROOT / 'Dockerfile').read_text()
    assert not re.search(r'(?m)^FROM\s+ghcr\.io/megamen32/', dockerfile)


def test_the_release_description_covers_the_voice_modules(tmp_path):
    module = load_voice_container()
    voice = tmp_path / 'src/universal_userio/voice'
    voice.mkdir(parents=True)
    (voice / 'one.py').write_text('ONE = 1\n')
    (voice / 'notes.txt').write_text('not code\n')
    assert module.describe_release(tmp_path, 'a' * 40) == {
        'revision': 'a' * 40,
        'modules': {'src/universal_userio/voice/one.py': hashlib.sha256(b'ONE = 1\n').hexdigest()},
    }


def test_an_image_without_the_private_adapter_is_verified_by_its_modules(tmp_path):
    module = load_voice_container()
    (tmp_path / 'one.py').write_text('ONE = 1\n')
    release = {'modules': {'one.py': hashlib.sha256(b'ONE = 1\n').hexdigest()}}
    adapter = tmp_path / 'adapter.py'
    assert module.payload_matches(release, tmp_path, adapter)
    (tmp_path / 'one.py').write_text('ONE = 2\n')
    assert not module.payload_matches(release, tmp_path, adapter)


def test_a_promised_adapter_must_be_present_and_exact(tmp_path):
    module = load_voice_container()
    adapter = tmp_path / 'adapter.py'
    release = {'modules': {}, 'adapter_sha256': hashlib.sha256(b'adapter').hexdigest()}
    assert not module.payload_matches(release, tmp_path, adapter)
    adapter.write_bytes(b'other')
    assert not module.payload_matches(release, tmp_path, adapter)
    adapter.write_bytes(b'adapter')
    assert module.payload_matches(release, tmp_path, adapter)


def test_a_supplied_release_description_is_never_replaced(tmp_path):
    module = load_voice_container()
    target = tmp_path / 'release.json'
    module.write_missing_release(target, tmp_path, 'unknown')
    assert json.loads(target.read_text())['revision'] == 'unknown'
    target.write_text('{"revision": "supplied"}')
    module.write_missing_release(target, tmp_path, 'unknown')
    assert json.loads(target.read_text()) == {'revision': 'supplied'}
