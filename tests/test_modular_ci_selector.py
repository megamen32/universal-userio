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


def test_provider_leaf_wire_and_voice_projection_cases_and_shared_workflows():
    wire=select(change('src/universal_userio/channels/max_wire.py'))
    assert wire['mode']=='selected' and wire['modules']==['max_protocol']
    assert {'tests/test_max_wire.py','tests/test_max_web_delivery.py','tests/test_http_api_max_attachments.py'}<=set(wire['tests'])
    pure=select(change('src/universal_userio/voice/secretary_chat_projection.py'))
    assert pure['mode']=='selected' and 'tests/test_voice_engine_matrix_gate.py' in pure['tests']
    assert select(change('src/universal_userio/channels/max_client.py'))['requires_full_suite']
    assert select(change('src/universal_userio/voice/agentcall_recording_transcribe.py'))['requires_full_suite']
    assert select(change('src/universal_userio/matrix_rtc_crypto.py'))['requires_full_suite']


def test_changed_boundary_test_selects_all_consumers_and_renamed_unmapped_forces_full():
    result=select(change('tests/test_http_api_max_attachments.py'))
    assert {'files','max_protocol','web_upload'}<=set(result['modules'])
    assert select({'status':'R100','old_path':'src/universal_userio/channels/telegram_media.py',
                   'new_path':'src/universal_userio/channels/new_impl.py'})['requires_full_suite']
    assert select(change('src/universal_userio/channels/vk_personal.py'))['requires_full_suite']


def test_observed_imports_guard_no_missing_fixture_consumer_or_uncertain_dispatch():
    manifest=selector.read_manifest(MANIFEST)
    changes=[change('src/universal_userio/channels/max_wire.py')]
    paths={
        'src/universal_userio/channels/max_wire.py':'def encode(x): return x',
        'src/universal_userio/channels/max_client.py':'from .max_wire import encode',
        'tests/test_max_wire.py':'from universal_userio.channels.max_wire import encode',
        'tests/test_max_live_contract.py':'from universal_userio.channels.max_client import encode',
        'tests/test_unmapped_fixture_consumer.py':'from test_max_wire import encode',
    }
    result=selector.audit_python_imports(manifest,changes,paths)
    assert result['requires_full_suite']
    assert any(r.get('reason')=='observed_test_importer_not_selected' and
               'tests/test_unmapped_fixture_consumer.py' in r['paths'] for r in result['reasons'])
    del paths['tests/test_unmapped_fixture_consumer.py']
    assert not selector.audit_python_imports(manifest,changes,paths)['requires_full_suite']
    paths['src/universal_userio/channels/max_wire.py']='import importlib\ndef f(name): return importlib.import_module(name)'
    assert selector.audit_python_imports(manifest,changes,paths)['requires_full_suite']


def test_telemost_transport_cluster_covers_live_observed_import_closure():
    import subprocess
    manifest=selector.read_manifest(MANIFEST)
    paths=subprocess.check_output(['git','-C',str(ROOT),'ls-files','-z']).decode().split('\0')
    files={p:(ROOT/p).read_text(encoding='utf-8') for p in paths
           if p.endswith('.py') and p.startswith(('src/','tests/'))}
    expected={'tests/test_telemost.py','tests/test_telemost_live.py',
              'tests/test_telemost_reconciliation.py','tests/test_telemost_signaling.py',
              'tests/test_meeting_recording_tokens.py','tests/test_container_runtime.py'}
    for module in ('transport','worker'):
        changes=[change(f'src/universal_userio/telemost/{module}.py')]
        result=selector.audit_python_imports(manifest,changes,files)
        assert result['mode']=='selected',result
        assert result['modules']==['telemost_transport']
        assert expected <= set(result['tests'])
        assert 'tests/test_channels_email.py' not in result['tests']
        assert result['import_audit']['coverage']=='observed_python_imports_only'
    # A caller importing the transport's test fixture is new observed
    # transitive evidence, not justification to silently omit that test.
    files['tests/test_telemost_unknown_consumer.py']='from test_telemost_signaling import test_requested_stop_is_not_partial'
    assert selector.audit_python_imports(manifest,[change('src/universal_userio/telemost/transport.py')],files)['requires_full_suite']
    assert select(change('src/universal_userio/telemost/meetings.py'))['requires_full_suite']
    assert select(change('src/universal_userio/telemost/__init__.py'))['requires_full_suite']
    assert select(change('src/universal_userio/telemost/client.py'))['requires_full_suite']
