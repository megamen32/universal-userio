"""Selector Git-evidence adapter: synthetic repositories, no CI/provider calls."""
from pathlib import Path
import subprocess

import pytest

from tools import select_git_tests as selector


def git(repo,*args):
    return subprocess.check_output(['git','-C',str(repo),*args],stderr=subprocess.STDOUT).decode().strip()


def commit(repo,message):
    git(repo,'add','-A')
    git(repo,'-c','user.name=Fixture','-c','user.email=fixture@example.invalid','commit','-m',message)
    return git(repo,'rev-parse','HEAD')


@pytest.fixture
def repo(tmp_path):
    git(tmp_path,'init','-b','main')
    files={
        'ci/test-modules.toml':'''version = 1
policy_tests = ["tests/test_policy.py"]
docs_only = ["docs/guide.md"]
full_paths = ["ci/test-modules.toml", "src/pkg/shared.py"]
[modules.mail]
sources = ["src/pkg/mail.py","src/pkg/mail renamed.py"]
tests = ["tests/test_mail.py"]
boundary = []
depends_on = []
[modules.files]
sources = ["src/pkg/files.py"]
tests = ["tests/test_files.py"]
boundary = []
depends_on = []
''',
        'src/pkg/mail.py':'def f(): return 1\n',
        'src/pkg/files.py':'def g(): return 2\n',
        'src/pkg/shared.py':'def common(): return 0\n',
        'tests/test_policy.py':'pass\n',
        'tests/test_mail.py':'from pkg.mail import f\n',
        'tests/test_files.py':'from pkg.files import g\n',
        'docs/guide.md':'guide\n',
    }
    for path,text in files.items():
        target=tmp_path/path
        target.parent.mkdir(parents=True,exist_ok=True)
        target.write_text(text)
    return tmp_path,commit(tmp_path,'base')


def test_nul_diff_keeps_exact_rename_copy_and_deleted_paths():
    raw=b'M\0src/a space.py\0R100\0src/old.py\0src/new name.py\0D\0src/dead.py\0C75\0x\0y\0'
    assert selector.parse_name_status_z(raw)==[
        {'status':'M','path':'src/a space.py'},
        {'status':'R100','old_path':'src/old.py','new_path':'src/new name.py'},
        {'status':'D','path':'src/dead.py'},
        {'status':'C75','old_path':'x','new_path':'y'},
    ]
    for malformed in [b'R100\0old\0',b'M\0a',b'U\0a\0',b'M\0\xff\0']:
        with pytest.raises(ValueError):
            selector.parse_name_status_z(malformed)


def test_exact_head_selected_and_dirty_working_tree_ignored(repo):
    root,base=repo
    (root/'src/pkg/mail.py').write_text('def f(): return 7\n')
    head=commit(root,'mail change')
    (root/'src/pkg/shared.py').write_text('dirty worktree not committed')
    result=selector.select_git(root,base,head,event='pull_request')
    assert result['mode']=='selected', result
    assert result['base_sha']==base and result['head_sha']==head
    assert result['modules']==['mail']
    assert 'tests/test_mail.py' in result['tests'] and 'tests/test_files.py' not in result['tests']
    assert result['shadow_only'] and not result['requires_full_suite']
    assert len(result['diff_sha256'])==64 and set(result['python_graph_source_sha256'])=={'base','head'}
    assert result['import_audit']['base']['coverage']=='observed_python_imports_only'
    assert result['import_audit']['head']['coverage']=='observed_python_imports_only'
    assert git(root,'rev-parse','HEAD')==head


def test_rename_old_and_new_and_source_deletion_use_both_graphs(repo):
    root,base=repo
    git(root,'mv','src/pkg/mail.py','src/pkg/mail renamed.py')
    head=commit(root,'rename source')
    result=selector.select_git(root,base,head,event='pull_request')
    assert result['mode']=='selected',result
    assert result['changes']==[{'status':'R100','old_path':'src/pkg/mail.py','new_path':'src/pkg/mail renamed.py'}]
    (root/'src/pkg/mail renamed.py').unlink()
    removed=commit(root,'remove known source')
    result=selector.select_git(root,head,removed,event='pull_request')
    assert result['mode']=='selected',result
    assert result['changes']==[{'status':'D','path':'src/pkg/mail renamed.py'}]


def test_new_unmapped_fixture_consumer_in_head_requires_full(repo):
    root,base=repo
    (root/'src/pkg/mail.py').write_text('def f(): return 9\n')
    (root/'tests/test_other.py').write_text('from test_mail import f\n')
    head=commit(root,'unknown consumer')
    result=selector.select_git(root,base,head,event='pull_request')
    assert result['requires_full_suite']


def test_preexisting_unmapped_importer_in_base_graph_denies_selective_proof(repo):
    root,_=repo
    (root/'tests/test_other.py').write_text('from test_mail import f\n')
    base=commit(root,'existing unclassified consumer')
    (root/'src/pkg/mail.py').write_text('def f(): return 3\n')
    head=commit(root,'mail only')
    result=selector.select_git(root,base,head,event='pull_request')
    assert result['requires_full_suite'] and any(
        reason.get('reason')=='observed_test_importer_not_selected'
        for reason in result['reasons'])


@pytest.mark.parametrize('event',['merge_group','push','release','schedule','manual','workflow_dispatch'])
def test_integrated_protected_events_are_always_full(repo,event):
    root,base=repo
    (root/'src/pkg/mail.py').write_text('def f(): return 8\n')
    head=commit(root,'mail change')
    result=selector.select_git(root,base,head,event=event)
    assert result['requires_full_suite']
    assert result['base_sha']==base and result['head_sha']==head


def test_missing_refs_divergence_and_manifest_changes_are_full(repo):
    root,base=repo
    (root/'src/pkg/mail.py').write_text('def f(): return 8\n')
    branch=commit(root,'mail change')
    git(root,'checkout','--detach',base)
    (root/'src/pkg/files.py').write_text('def g(): return 3\n')
    other=commit(root,'other change')
    assert selector.select_git(root,other,branch,event='pull_request')['requires_full_suite']
    assert selector.select_git(root,base,'a'*40,event='pull_request')['requires_full_suite']
    assert selector.select_git(root,'main',branch,event='pull_request')['requires_full_suite']
    p=root/'ci/test-modules.toml'
    p.write_text(p.read_text()+'\n# changed policy\n')
    changed=commit(root,'manifest change')
    assert selector.select_git(root,other,changed,event='pull_request')['requires_full_suite']


def test_workflow_only_selects_actual_event_merge_candidate(repo):
    root,base=repo
    git(root,'checkout','-b','feature')
    (root/'src/pkg/mail.py').write_text('def f(): return 7\n')
    source=commit(root,'mail change')
    git(root,'checkout','main')
    git(root,'-c','user.name=Fixture','-c','user.email=fixture@example.invalid',
        'merge','--no-ff','feature','-m','event merge')
    candidate=git(root,'rev-parse','HEAD')
    event={'GITHUB_EVENT_NAME':'pull_request','GITHUB_SHA':candidate,
           'USERIO_PR_BASE_SHA':base,'USERIO_PR_HEAD_SHA':source}
    result=selector.workflow_shadow(root,event)
    assert result['mode']=='selected', result
    assert result['head_sha']==candidate and result['pr_head_sha']==source
    for key,value in [('USERIO_PR_HEAD_SHA',base),('USERIO_PR_BASE_SHA',source),
                      ('GITHUB_SHA',source),('USERIO_PR_HEAD_SHA','')]:
        result=selector.workflow_shadow(root,{**event,key:value})
        assert result['requires_full_suite'] and result['shadow_only']
    assert selector.workflow_shadow(root,{'GITHUB_EVENT_NAME':'push',
        'GITHUB_SHA':candidate})['requires_full_suite']


def test_workflow_shadow_step_keeps_full_required_gate():
    workflow=(Path(__file__).resolve().parents[1]/'.github/workflows/public-build.yml').read_text()
    marker='      - name: Log modular CI shadow decision (full suite remains mandatory)\n'
    assert workflow.count(marker)==1
    before,after=workflow.split(marker)
    step,rest=after.split('      - name: Install what the tests take from the system\n',1)
    assert 'github.event.pull_request.base.sha' in step
    assert 'github.event.pull_request.head.sha' in step
    assert 'python -m tools.select_git_tests --workflow-shadow' in step
    assert 'GITHUB_OUTPUT' not in step
    assert 'if:' not in step
    assert '\n      - run: python -m pytest -q -n auto\n' in rest
    assert 'fetch-depth: 0' in before


def test_existing_public_gate_runs_locked_shared_core_and_one_wire_fixture():
    root=Path(__file__).resolve().parents[1]
    workflow=(root/'.github/workflows/public-build.yml').read_text()
    test_job=workflow.split('  tests:\n',1)[1].split('\n  web:',1)[0]
    marker='      - name: Test shared Rust core and compiled wire parity\n'
    assert test_job.count(marker)==1
    before,after=test_job.split(marker)
    step,full_gate=after.split('      - run: python -m pytest -q -n auto\n',1)
    assert 'rustup toolchain install 1.95.0 --profile minimal' in before
    assert 'python -m pip install ' in before
    assert 'if:' not in step and 'continue-on-error:' not in step
    # The shared crate gate and the standalone example both use the same
    # manifest; require each exact command once rather than counting a prefix.
    commands = [line.strip() for line in step.splitlines()]
    assert commands.count('cargo +1.95.0 test --locked --manifest-path rust/userio-core/Cargo.toml') == 1
    standalone_marker = '      - name: Compare standalone prepared pure-command processes (not service performance)\n'
    assert step.count(standalone_marker) == 1
    standalone = step.split(standalone_marker, 1)[1]
    standalone_commands = [line.strip() for line in standalone.splitlines()]
    assert standalone_commands.count('cargo +1.95.0 test --locked --manifest-path rust/userio-core/Cargo.toml --example userio-core-bench') == 1
    assert standalone_commands.count('cargo +1.95.0 build --locked --release --manifest-path rust/userio-core/Cargo.toml --example userio-core-bench') == 1
    assert standalone_commands.count('python -I scripts/benchmark_standalone_core.py --source-root "$GITHUB_WORKSPACE" --rust-bin rust/userio-core/target/release/examples/userio-core-bench --rows 1000 --warm-repeat 7') == 1
    assert step.count('cargo +1.95.0 build --locked --manifest-path rust/userio-core/Cargo.toml --bin userio-core')==1
    assert step.count('PYTHONPATH=src python tests/test_rust_delivery_state_reference.py --binary rust/userio-core/target/debug/userio-core')==1
    assert 'test_rust_core_read_contract_reference.py --binary' not in step
    assert test_job.count('python -m pip wheel --no-deps') == 1
    assert 'RUSTUP_TOOLCHAIN=1.95.0 python -m pip wheel --no-deps' in before
    assert 'python -m venv "$RUNNER_TEMP/userio-test-venv"' in before
    assert 'python -m pip install "${wheels[0]}[test,fast-agent,telegram,max,chatgpt,matrix-calls,telemost]" pytest-xdist' in before
    assert 'working-directory: ${{ runner.temp }}' in before
    assert 'env -u USERIO_CORE_READ_VALIDATION -u PYTHONPATH python -I "$GITHUB_WORKSPACE/scripts/check_installed_native_core.py"' in before
    assert 'sha256sum "$native_path" > "$RUNNER_TEMP/userio-native-tested.sha256"' in before
    assert 'USERIO_TEST_NATIVE_CORE=1 python -m pytest -q tests/test_rust_core_read_binding.py' in step
    assert 'tests/test_rust_core_read_binding.py tests/test_rust_core_message_cutover.py' in step
    assert 'tests/test_rust_core_bulk_differential.py' in step
    assert test_job.count('--manifest-path rust/userio-core-python/Cargo.toml') == 0
    assert 'PYTHONPATH="$native_dir:src"' not in test_job
    assert 'lib_userio_core.so' not in test_job
    assert test_job.count('actions/upload-artifact@') == 1
    assert (root/'rust/userio-core-python/Cargo.lock').is_file()
    record, upload = full_gate.split('      - name: Upload exact tested native extension\n', 1)
    main_only = "if: github.event_name != 'pull_request' && github.ref == 'refs/heads/main'"
    assert main_only in record and main_only in upload
    assert 'test "$(git rev-parse HEAD)" = "$GITHUB_SHA"' in record
    assert 'sha256sum -c "$RUNNER_TEMP/userio-native-tested.sha256"' in record
    assert 'cp "$native_path" "$native_artifact_dir/_userio_core.abi3.so"' in record
    assert 'sha256sum _userio_core.abi3.so | tee SHA256SUMS' in record
    assert '> SOURCE_SHA' in record
    assert 'actions/upload-artifact@ea165f8d65b6e75b540449e92b4886f43607fa02' in upload
    assert 'name: userio-native-core-${{ github.sha }}' in upload
    paths = upload.split('          path: |\n', 1)[1].split('          if-no-files-found:', 1)[0].splitlines()
    assert [path.strip() for path in paths] == [
        '${{ runner.temp }}/userio-native-core-artifact/_userio_core.abi3.so',
        '${{ runner.temp }}/userio-native-core-artifact/SHA256SUMS',
        '${{ runner.temp }}/userio-native-core-artifact/SOURCE_SHA',
    ]
    assert (root/'rust/userio-core/Cargo.lock').is_file()
