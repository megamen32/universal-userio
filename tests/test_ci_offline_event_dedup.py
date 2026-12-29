"""Static regression guard for this narrow event-only workflow change.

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

ROOT=Path(__file__).resolve().parents[1]
FIXTURE=json.loads((ROOT/'tests/fixtures/ci_offline_event_dedup.json').read_text())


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
            return "    tags: ['**']" in blocks[event]
        if branch!='main':
            return False
    return any(fnmatch.fnmatchcase(path,pattern)
               for path in changed for pattern in paths(blocks[event]))


@pytest.mark.parametrize('filename',sorted(FIXTURE))
def test_event_only_dedup_keeps_exact_offline_jobs_permissions_and_paths(filename):
    before=FIXTURE[filename]
    name,blocks,body=read_event_blocks((ROOT/'.github/workflows'/filename).read_text())
    assert name==before['workflow_name']
    assert set(blocks)=={'push','pull_request','workflow_dispatch'}
    assert blocks['push'][:3]==['    branches: [main]',"    tags: ['**']", '    paths:']
    assert blocks['pull_request'][0]=='    paths:'
    assert not blocks['workflow_dispatch']
    assert paths(blocks['push'])==paths(blocks['pull_request'])==before['paths']
    assert hashlib.sha256(body.encode()).hexdigest()==before['permissions_and_jobs_sha256']
    assert re.findall(r'^  (\w+):$',body.split('jobs:',1)[1],re.M)==['offline']


@pytest.mark.parametrize('filename',sorted(FIXTURE))
def test_pr_main_tag_and_manual_retained_feature_push_not_duplicated(filename):
    _,blocks,_=read_event_blocks((ROOT/'.github/workflows'/filename).read_text())
    changed=['src/universal_userio/messenger.py']
    assert expected_event_matches(blocks,'push',branch='main',changed=changed)
    assert not expected_event_matches(blocks,'push',branch='feature/qa',changed=changed)
    assert expected_event_matches(blocks,'pull_request',branch='feature/qa',changed=changed)
    assert expected_event_matches(blocks,'pull_request',branch='release/qa',changed=changed)
    assert expected_event_matches(blocks,'push',tag='v1.0.0',changed=[])
    assert expected_event_matches(blocks,'workflow_dispatch',branch='feature/no-pr')
    assert not expected_event_matches(blocks,'pull_request',changed=['README.md'])
    assert not expected_event_matches(blocks,'push',branch='main',changed=['README.md'])
