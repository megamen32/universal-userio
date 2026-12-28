"""Pure modular-CI shadow selector. No workflow or external service."""
import importlib.util
from pathlib import Path

import pytest

ROOT = Path(__file__).resolve().parents[1]
SPEC = importlib.util.spec_from_file_location('modular_selector', ROOT / 'tools/select_tests.py')
selector = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(selector)
MANIFEST = ROOT / 'ci/test-modules.toml'


def select(*changes):
    return selector.select(selector.read_manifest(MANIFEST), changes)


def change(path, status='M'):
    return {'status': status, 'path': path}


def test_mail_only_selects_local_and_contract_tests_and_not_voice():
    result = select(change('src/universal_userio/gmail_sent_reconciliation.py'))
    assert result['mode'] == 'selected' and not result['requires_full_suite']
    assert 'mail' in result['modules'] and 'voice_archive' not in result['modules']
    assert 'tests/test_gmail_sent_reconciliation.py' in result['tests']
    assert 'tests/test_connector_contract_external.py' in result['tests']
    assert 'tests/test_remove_after.py' in result['tests']
    assert 'tests/test_agentcall_archive_readback.py' not in result['tests']


@pytest.mark.parametrize('path', [
    'src/universal_userio/contracts.py', 'src/universal_userio/store.py',
    'src/universal_userio/scoped_permissions.py', 'src/universal_userio/connector_contract.py',
    'src/userio_adapter_sdk/__init__.py','pyproject.toml','tests/conftest.py',
    'tools/select_tests.py','ci/test-modules.toml','tests/test_unmapped.py','src/unknown.py',
])
def test_shared_and_unknown_changes_force_full(path):
    result=select(change(path))
    assert result['mode'] == 'full' and result['requires_full_suite']


def test_rename_old_and_new_module_and_deleted_test():
    result=select({'status':'R100','old_path':'src/universal_userio/gmail_ingress.py',
        'new_path':'src/universal_userio/messenger_uploads.py'})
    assert result['mode']=='selected' and {'mail','files'} <= set(result['modules'])
    assert 'tests/test_email_reply_headers.py' in result['tests']
    # Deleting tests requires broad coverage review; no selected command
    # can treat a missing test path as success.
    deleted=select(change('tests/test_email_reply_headers.py','D'))
    assert deleted['mode']=='full'
    assert 'tests/test_email_reply_headers.py' in deleted['deleted_tests']
    dropped=select(change('src/universal_userio/gmail_ingress.py','D'))
    assert dropped['mode']=='selected' and 'mail' in dropped['modules']
    assert select({'status':'R100','old_path':'src/no-owner.py','new_path':'src/universal_userio/gmail_ingress.py'})['mode']=='full'


def test_bad_diff_empty_unknown_and_invalid_manifest_force_full():
    assert select()['mode']=='full'
    assert select({'status':'R100','new_path':'src/universal_userio/gmail_ingress.py'})['mode']=='full'
    assert select(change('../outside'))['mode']=='full'
    assert select(change('src/universal_userio/gmail_ingress.py','T'))['mode']=='full'
    assert select({'status':'R999','old_path':'src/universal_userio/gmail_ingress.py','new_path':'src/universal_userio/messenger_uploads.py'})['mode']=='full'
    assert selector.select({'modules': {}}, [change('x')])['mode']=='full'


def test_transitive_dependents_and_exact_docs_allowlist():
    manifest=selector.read_manifest(MANIFEST)
    manifest['modules']['web_upload']['depends_on']=['files']
    result=selector.select(manifest,[change('src/universal_userio/messenger_uploads.py')])
    assert {'files','web_upload'} <= set(result['modules'])
    assert 'web/universal-userio-web/src/upload-counter-read.test.mjs' in result['tests']
    assert select(change('.planning/modular-ci-roadmap.md'))['mode']=='docs_only'
    assert select(change('docs/connector-contract-v1.md'))['mode']=='full'


def test_inventory_classifies_every_path_and_checks_all_referenced_tests():
    import subprocess
    paths=subprocess.check_output(['git','-C',str(ROOT),'ls-files','-z']).decode().split('\0')
    paths=[p for p in paths if p]
    manifest=selector.read_manifest(MANIFEST)
    result=selector.inventory(manifest,paths)
    tests=[p for p in paths if p.startswith('tests/test_') and p.endswith('.py')]
    assert set(tests) <= set(result)
    assert all(result[p]['mode'] in {'selected','full'} for p in tests)
    assert result['tests/test_gmail_ingress.py']['mode']=='selected'
    # Unmapped files explicitly keep full; prototype cannot activate CI.
    assert any(result[p]['mode']=='full' for p in tests)
    assert not selector.missing_test_paths(manifest,ROOT)
