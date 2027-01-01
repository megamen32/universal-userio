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
# A tag push ignores path filters, so an archive tag would start every workflow that takes tags.
TAGS="    tags: ['**', '!archive/**']"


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
    if event in {'workflow_dispatch','workflow_call'}:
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
    # Reusable workflows are called by standing integration, not PR events.
    assert set(blocks)=={'push','workflow_call','workflow_dispatch'}
    assert not blocks['workflow_call']
    assert blocks['push'][:3]==['    branches: [main]',TAGS, '    paths:']
    assert not blocks['workflow_dispatch']
    assert paths(blocks['push'])==before['paths']
    assert hashlib.sha256(body.encode()).hexdigest()==before['permissions_and_jobs_sha256']
    assert re.findall(r'^  (\w+):$',body.split('jobs:',1)[1],re.M)==['offline']


@pytest.mark.parametrize('filename',sorted(FIXTURE))
def test_pr_main_tag_and_manual_retained_feature_push_not_duplicated(filename):
    _,blocks,_=read_event_blocks((ROOT/'.github/workflows'/filename).read_text())
    changed=['src/universal_userio/messenger.py']
    assert expected_event_matches(blocks,'push',branch='main',changed=changed)
    assert not expected_event_matches(blocks,'push',branch='feature/qa',changed=changed)
    assert not expected_event_matches(blocks,'pull_request',branch='feature/qa',changed=changed)
    assert not expected_event_matches(blocks,'pull_request',branch='release/qa',changed=changed)
    assert expected_event_matches(blocks,'workflow_call',changed=changed)
    assert expected_event_matches(blocks,'push',tag='v1.0.0',changed=[])
    assert not expected_event_matches(blocks,'push',tag='archive/dot/old-work',changed=changed)
    assert expected_event_matches(blocks,'workflow_dispatch',branch='feature/no-pr')
    assert not expected_event_matches(blocks,'pull_request',changed=['README.md'])
    assert not expected_event_matches(blocks,'push',branch='main',changed=['README.md'])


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
