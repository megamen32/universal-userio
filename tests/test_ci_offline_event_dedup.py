"""Static regression guard for offline workflows routed through standing CI.

No GitHub action is started; expected workflow/job names, path filters and
permissions+job body are frozen from the inspected pre-change source.
Updating those bodies intentionally requires updating this fixture in review.
"""
import fnmatch
import hashlib
import json
import re
from pathlib import Path

import pytest
import yaml

ROOT=Path(__file__).resolve().parents[1]
FIXTURE=json.loads((ROOT/'tests/fixtures/ci_offline_event_dedup.json').read_text())
# A tag push ignores path filters, so an archive tag would start every workflow that takes tags.
TAGS="    tags: ['**', '!archive/**']"
WORKFLOWS = ROOT / '.github/workflows'
WRAPPER = WORKFLOWS / 'integration-ci.yml'
WRAPPER_PATHS_GUARD = (
    "github.event_name == 'push' || (!github.event.pull_request.draft && "
    "(github.event.pull_request.head.repo.full_name != github.repository || vars.INTEGRATION_CI == 'off'))"
)


def standing_routes():
    workflow = yaml.safe_load(WRAPPER.read_text())
    events = workflow[True]  # YAML 1.1 spells the on key as True
    assert set(events) == {'push', 'pull_request'}
    assert events['push'] == {'branches': ['integration']}
    assert events['pull_request'] == {
        'types': ['opened', 'synchronize', 'reopened', 'ready_for_review', 'labeled']
    }
    assert workflow['permissions'] == {'contents': 'read'}
    paths_job = workflow['jobs']['paths']
    assert paths_job['if'] == WRAPPER_PATHS_GUARD
    assert paths_job['permissions'] == {'contents': 'read', 'pull-requests': 'read'}
    assert paths_job['outputs'] == {
        'lanes': '${{ steps.lanes.outputs.changes }}',
        'public-build': '${{ steps.public-build.outputs.build }}',
    }
    filter_steps = {step.get('id'): step for step in paths_job['steps']}
    lane_filter = filter_steps['lanes']
    assert lane_filter['uses'] == 'dorny/paths-filter@0e4a8c6effa4802afeda77dc8d303f8176d7dfad'
    assert lane_filter['with']['base'] == 'main'
    assert lane_filter['with']['ref'] == "${{ github.event_name == 'push' && github.sha || '' }}"
    return workflow['jobs'], yaml.safe_load(lane_filter['with']['filters'])


def assert_called_lane(jobs, lane):
    assert jobs[lane] == {
        'needs': 'paths',
        'if': "contains(fromJSON(needs.paths.outputs.lanes || '[]'), '%s')" % lane,
        'uses': f'./.github/workflows/{lane}.yml',
    }


def standing_lane_matches(patterns, event, *, branch=None, changed=(),
                          own=True, draft=False, integration_off=False):
    """Model the exact checked wrapper trigger, paths guard and lane selection."""
    routed = (event == 'push' and branch == 'integration') or (
        event == 'pull_request' and not draft and (not own or integration_off)
    )
    return routed and any(fnmatch.fnmatchcase(path, pattern)
                          for path in changed for pattern in patterns)


def read_event_blocks(text):
    head,body=text.split('permissions:',1)
    lines=head.splitlines()
    assert lines[1]=='on:'
    blocks={}
    for line in lines[2:]:
        match=re.fullmatch(r'  (\w+):',line)
        if match:
            key=match.group(1)
            assert key not in blocks
            blocks[key]=[]
        else:
            assert key in blocks and line.startswith('    ')
            blocks[key].append(line)
    return lines[0].removeprefix('name: '),blocks,'permissions:'+body


def paths(lines):
    return [m.group(1) for line in lines
            if (m:=re.fullmatch(r"      - '([^']+)'",line))]


def expected_event_matches(blocks,event,*,branch=None,tag=None,changed=()):
    """Narrow model for only the exact supported fixture patterns.

    GitHub Actions itself remains the scheduler; this checks the intended
    branch/tag/path rule combinations, not a general workflow evaluator.
    """
    if event not in blocks:
        return False
    if event=='workflow_dispatch':
        return True
    if event=='push':
        if tag is not None:
            return TAGS in blocks[event] and not fnmatch.fnmatchcase(tag,'archive/*')
        if branch!='main':
            return False
    return any(fnmatch.fnmatchcase(path,pattern)
               for path in changed for pattern in paths(blocks[event]))


@pytest.mark.parametrize('filename',sorted(FIXTURE))
def test_event_only_dedup_keeps_exact_offline_jobs_permissions_and_paths(filename):
    before=FIXTURE[filename]
    name,blocks,body=read_event_blocks((ROOT/'.github/workflows'/filename).read_text())
    assert name==before['workflow_name']
    assert set(blocks)=={'push','workflow_call','workflow_dispatch'}
    assert blocks['push'][:3]==['    branches: [main]',TAGS, '    paths:']
    assert not blocks['workflow_call']
    assert not blocks['workflow_dispatch']
    jobs, lanes = standing_routes()
    lane = Path(filename).stem
    assert_called_lane(jobs, lane)
    assert paths(blocks['push']) == lanes[lane] == before['paths']
    # A reusable workflow must not share the caller's concurrency group.
    # Normalize only this exact, intentional group rename before hashing the
    # original permissions and jobs; every job and its steps remain frozen.
    current_group = '  group: "' + lane + '-${{ github.ref }}"'
    original_group = '  group: "${{ github.workflow }}-${{ github.ref }}"'
    assert body.count(current_group) == 1
    original_body = body.replace(current_group, original_group, 1)
    assert hashlib.sha256(original_body.encode()).hexdigest() == before['permissions_and_jobs_sha256']
    assert re.findall(r'^  (\w+):$',body.split('jobs:',1)[1],re.M)==['offline']


@pytest.mark.parametrize('filename',sorted(FIXTURE))
def test_pr_main_tag_and_manual_retained_feature_push_not_duplicated(filename):
    _,blocks,_=read_event_blocks((ROOT/'.github/workflows'/filename).read_text())
    changed=['src/universal_userio/messenger.py']
    assert expected_event_matches(blocks,'push',branch='main',changed=changed)
    assert not expected_event_matches(blocks,'push',branch='feature/qa',changed=changed)
    jobs, lanes = standing_routes()
    lane = Path(filename).stem
    assert_called_lane(jobs, lane)
    patterns = lanes[lane]
    assert not expected_event_matches(blocks, 'pull_request', changed=changed)
    for branch in ('feature/qa', 'release/qa'):
        assert not standing_lane_matches(patterns, 'pull_request', branch=branch, changed=changed)
        assert standing_lane_matches(patterns, 'pull_request', branch=branch, changed=changed, own=False)
        assert standing_lane_matches(patterns, 'pull_request', branch=branch, changed=changed, integration_off=True)
        assert not standing_lane_matches(patterns, 'pull_request', branch=branch, changed=changed,
                                         own=False, draft=True)
        assert not standing_lane_matches(patterns, 'pull_request', branch=branch, changed=changed,
                                         integration_off=True, draft=True)
    assert standing_lane_matches(patterns, 'push', branch='integration', changed=changed)
    assert not standing_lane_matches(patterns, 'push', branch='integration', changed=['README.md'])
    assert not standing_lane_matches(patterns, 'push', branch='main', changed=changed)
    assert not standing_lane_matches(patterns, 'push', branch='feature/qa', changed=changed)
    assert not standing_lane_matches(patterns, 'pull_request', own=False, changed=['README.md'])
    assert not expected_event_matches(blocks, 'push', branch='integration', changed=changed)
    assert expected_event_matches(blocks,'push',tag='v1.0.0',changed=[])
    assert not expected_event_matches(blocks,'push',tag='archive/dot/old-work',changed=changed)
    assert expected_event_matches(blocks,'workflow_dispatch',branch='feature/no-pr')
    assert not expected_event_matches(blocks,'pull_request',changed=['README.md'])
    assert not expected_event_matches(blocks,'push',branch='main',changed=['README.md'])


def test_standing_wrapper_preserves_all_moved_pr_paths_and_calls():
    # Path lists were read from pre-migration f8f7379c^, not the new wrapper.
    expected = json.loads((ROOT / 'tests/fixtures/standing_integration_paths.json').read_text())
    jobs, lanes = standing_routes()
    assert lanes == expected
    assert set(jobs) == set(expected) | {'project', 'paths', 'public-build', 'new-file-limits'}
    for lane in expected:
        assert_called_lane(jobs, lane)
        called = yaml.safe_load((WORKFLOWS / f'{lane}.yml').read_text())
        events = called[True]
        assert 'workflow_call' in events
        assert 'pull_request' not in events
    assert jobs['public-build'] == {
        'needs': 'paths',
        'if': "github.event_name == 'push' || needs.paths.outputs.public-build == 'true'",
        'uses': './.github/workflows/public-build.yml',
    }
    assert jobs['new-file-limits'] == {
        'needs': 'paths',
        'uses': './.github/workflows/new-file-limits.yml',
    }
    for lane in ('public-build', 'new-file-limits'):
        events = yaml.safe_load((WORKFLOWS / f'{lane}.yml').read_text())[True]
        assert 'workflow_call' in events
        assert 'pull_request' not in events
        assert events['push'] == {'branches': ['main']}
    assert 'workflow_dispatch' in yaml.safe_load((WORKFLOWS / 'public-build.yml').read_text())[True]
    public_filter = next(step for step in jobs['paths']['steps'] if step.get('id') == 'public-build')
    assert public_filter['if'] == "github.event_name == 'pull_request'"
    assert public_filter['with']['predicate-quantifier'] == 'every'
    assert yaml.safe_load(public_filter['with']['filters']) == {
        'build': ['!AGENTS.md', '!README.md', '!docs/**/*.md']
    }
    project = jobs['project']
    assert project['permissions'] == {'contents': 'read', 'actions': 'read'}
    assert project['uses'] == ('megamen32/agent-herder/.github/workflows/project-ci.yml@'
                               'd9cc856cd15cb905b42fcb23c0e24bbd99bd7305')
    assert project['with']['short'].splitlines() == [
        'python3 scripts/validate_no_credentials.py',
        'python3 scripts/validate_agent_plugin.py',
    ]


def push_starts_on_archive_tag(text):
    """Pure: a push block without a filter for refs, or with tags that take archive/**."""
    push=re.search(r'^  push:\n((?:    .*\n|\n)*)',text,re.M)
    if not push:
        return False
    tags=re.search(r'^    tags: (.+)$',push[1],re.M)
    return "'!archive/**'" not in tags[1] if tags else '    branches:' not in push[1]


def test_no_workflow_starts_on_an_archive_tag():
    assert push_starts_on_archive_tag("on:\n  push:\n    paths:\n      - 'a'\n")
    assert not push_starts_on_archive_tag("on:\n  push:\n    branches: [main]\n")
    found=[p.name for p in sorted((ROOT/'.github/workflows').glob('*.yml'))
           if push_starts_on_archive_tag(p.read_text())]
    assert found==[]
