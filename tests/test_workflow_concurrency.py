"""Workflow concurrency and standalone reference invocation source guards.

Pure function over the parsed workflow files: no GitHub, no subprocesses.
"""
from collections import Counter
from pathlib import Path
import shlex

import pytest
import yaml

ROOT = Path(__file__).resolve().parents[1]
WORKFLOW_DIR = ROOT / '.github' / 'workflows'
GROUP = '${{ github.workflow }}-${{ github.ref }}'
CANCEL = '${{ github.event_name == \'pull_request\' }}'


def _triggers(workflow):
    # PyYAML parses a bare `on` key as boolean True (YAML 1.1).
    triggers = workflow.get(True) or workflow.get('on') or {}
    return [triggers] if isinstance(triggers, str) else triggers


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


def test_workflow_push_checks_are_main_only_when_pr_checks_exist():
    offenders = []
    for path in sorted(WORKFLOW_DIR.glob('*.y*ml')):
        workflow = yaml.safe_load(path.read_text()) or {}
        triggers = _triggers(workflow)
        if 'pull_request' not in triggers or 'push' not in triggers:
            continue
        push = triggers['push']
        branches = push.get('branches') if isinstance(push, dict) else None
        if branches != ['main']:
            offenders.append(path.name)
    assert not offenders, (
        'workflows with pull_request checks must restrict push checks to main: '
        f'{offenders}'
    )


# Existing standalone read-store job only; these files belong to the
# already-merged draft counter-read/history/detail/context slice.
DRAFT_READ_REFERENCE_PATHS = (
    "tests/test_rust_draft_status_counter_read_reference.py",
    "tests/test_rust_draft_delivery_history_reference.py",
    "tests/test_rust_delivery_history_counter_read_cross_case.py",
    "tests/test_rust_draft_detail_history_reference.py",
    "tests/test_rust_draft_context_detail_reference.py",
    "tests/test_rust_draft_context_float_reference.py",
)
STANDALONE_READ_STORE_STEP = "Test standalone scoped Rust SQLite read-store slice"


def _draft_reference_offenders(workflow_text):
    workflow = yaml.safe_load(workflow_text)
    steps = workflow["jobs"]["tests"]["steps"]
    named = [step for step in steps if step.get("name") == STANDALONE_READ_STORE_STEP]
    if len(named) != 1:
        return [f"{STANDALONE_READ_STORE_STEP}: expected one step, found {len(named)}"]
    # The existing step has one explicit reference pytest invocation.
    # Parse its shell words, not substrings or paths in comments/other steps.
    commands = []
    lines = iter(named[0].get("run", "").splitlines())
    for line in lines:
        if line.lstrip().startswith("python -m pytest -q "):
            # POSIX escaped newline joins the existing formatted pytest
            # command; count logical arguments rather than physical lines.
            while line.endswith("\\"):
                continuation = next(lines, None)
                if continuation is None:
                    return [f"{STANDALONE_READ_STORE_STEP}: unterminated pytest command continuation"]
                line = line[:-1] + continuation
            try:
                words = shlex.split(line, comments=True)
            except ValueError as error:
                return [f"{STANDALONE_READ_STORE_STEP}: invalid pytest command: {error}"]
            commands.append(words[4:])
    if len(commands) != 1:
        return [f"{STANDALONE_READ_STORE_STEP}: expected one reference pytest invocation, found {len(commands)}"]
    counts = Counter(commands[0])
    return [
        f"{STANDALONE_READ_STORE_STEP}: {path}: expected exactly one argument, found {counts[path]}"
        for path in DRAFT_READ_REFERENCE_PATHS
        if counts[path] != 1
    ]


def test_standalone_read_store_draft_references_are_included_once():
    workflow = (WORKFLOW_DIR / "public-build.yml").read_text()
    assert all((ROOT / path).is_file() for path in DRAFT_READ_REFERENCE_PATHS)
    offenders = _draft_reference_offenders(workflow)
    assert not offenders, "\n".join(offenders)


@pytest.mark.parametrize("path", DRAFT_READ_REFERENCE_PATHS)
@pytest.mark.parametrize("count", (0, 2), ids=("omitted", "duplicate"))
def test_standalone_read_store_guard_reports_missing_or_duplicate_reference(path, count):
    workflow = (WORKFLOW_DIR / "public-build.yml").read_text()
    assert workflow.count(path) == 1
    modified = workflow.replace(path, " ".join([path] * count), 1)
    assert _draft_reference_offenders(modified) == [
        f"{STANDALONE_READ_STORE_STEP}: {path}: expected exactly one argument, found {count}"
    ]


def test_standalone_read_store_comment_does_not_count_as_reference_argument():
    workflow = (WORKFLOW_DIR / "public-build.yml").read_text()
    path = DRAFT_READ_REFERENCE_PATHS[-1]
    command, = [line for line in workflow.splitlines() if path in line]
    modified_command = command.replace(path, "") + f" # {path}"
    modified = workflow.replace(command, modified_command, 1)
    assert _draft_reference_offenders(modified) == [
        f"{STANDALONE_READ_STORE_STEP}: {path}: expected exactly one argument, found 0"
    ]
