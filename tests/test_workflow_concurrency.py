"""Every pull_request-triggering workflow cancels only superseded PR runs.

Pure function over the parsed workflow files: no GitHub, no subprocesses.
"""
from pathlib import Path

import yaml

ROOT = Path(__file__).resolve().parents[1]
WORKFLOW_DIR = ROOT / '.github' / 'workflows'
GROUP = '${{ github.workflow }}-${{ github.ref }}'
CANCEL = '${{ github.event_name == \'pull_request\' }}'


def _triggers(workflow):
    # PyYAML parses a bare `on` key as boolean True (YAML 1.1).
    return workflow.get(True) or workflow.get('on') or {}


def _offenders():
    offenders = []
    for path in sorted(WORKFLOW_DIR.glob('*.y*ml')):
        workflow = yaml.safe_load(path.read_text()) or {}
        if 'pull_request' not in _triggers(workflow):
            continue
        concurrency = workflow.get('concurrency') or {}
        if concurrency.get('group') != GROUP or concurrency.get('cancel-in-progress') != CANCEL:
            offenders.append(path.name)
    return offenders


def test_pull_request_workflows_cancel_superseded_runs():
    assert not _offenders(), (
        'workflows starting on pull_request must set concurrency '
        f'{{group: {GROUP!r}, cancel-in-progress: {CANCEL!r}}}: {_offenders()}'
    )
