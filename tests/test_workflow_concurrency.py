"""Workflow concurrency and standalone reference invocation source guards.

No GitHub access. Reference availability uses a bounded local Git index read.
"""
from collections import Counter
from fnmatch import fnmatchcase
from pathlib import Path, PurePosixPath
import shlex
import subprocess

import pytest
import yaml

ROOT = Path(__file__).resolve().parents[1]
WORKFLOW_DIR = ROOT / '.github' / 'workflows'
GROUP = '${{ github.workflow }}-${{ github.ref }}'
# A workflow that also runs on `closed` groups by PR number: a merged PR's ref is the base
# branch, so grouping by ref would cancel the run of the push to main.
CLOSING_GROUP = '${{ github.workflow }}-${{ github.event.pull_request.number || github.ref }}'
CANCEL = '${{ github.event_name == \'pull_request\' }}'


def _triggers(workflow):
    # PyYAML parses a bare `on` key as boolean True (YAML 1.1).
    triggers = workflow.get(True) or workflow.get('on') or {}
    return [triggers] if isinstance(triggers, str) else triggers


@pytest.mark.parametrize('lane', ['matrix-terminal-receipt', 'question-phone-route', 'isolated-matrix-media'])
def test_standing_bridge_components_select_the_required_lane(lane):
    wrapper = yaml.safe_load((WORKFLOW_DIR / 'integration-ci.yml').read_text())
    paths_job = wrapper['jobs']['paths']
    lane_filter = next(step for step in paths_job['steps'] if step.get('id') == 'lanes')
    patterns = yaml.safe_load(lane_filter['with']['filters'])[lane]
    bridge = ROOT / 'src/universal_userio/voice/agentcall_bridge'
    components = sorted(path.relative_to(ROOT).as_posix() for path in bridge.rglob('*.py'))
    assert components
    # A change to any extracted component selects the same standing lane;
    # the legacy entrypoint need not change, and the lane has no own PR run.
    missed = [path for path in components if not any(fnmatchcase(path, pattern) for pattern in patterns)]
    assert not missed, f'bridge components missing from {lane} CI paths: {missed}'
    called = yaml.safe_load((WORKFLOW_DIR / f'{lane}.yml').read_text())
    assert 'pull_request' not in _triggers(called)


def _offenders():
    offenders = []
    for path in sorted(WORKFLOW_DIR.glob('*.y*ml')):
        workflow = yaml.safe_load(path.read_text()) or {}
        triggers = _triggers(workflow)
        if 'pull_request' not in triggers:
            continue
        pull_request = triggers['pull_request'] if isinstance(triggers, dict) else None
        closes = 'closed' in ((pull_request or {}).get('types') or [])
        concurrency = workflow.get('concurrency') or {}
        expected_group = CLOSING_GROUP if closes else GROUP
        if path.name == 'integration-ci.yml':
            # Integration and PRs have separate groups, and each PR still
            # cancels only its own superseded runs.
            expected_group = ("${{ github.ref == 'refs/heads/integration' && "
                              "format('project-integration-{0}', github.repository) || "
                              "format('project-ci-{0}', github.ref) }}")
        if concurrency.get('group') != expected_group or concurrency.get('cancel-in-progress') != CANCEL:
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
        expected = ['integration'] if path.name == 'integration-ci.yml' else ['main']
        if branches != expected:
            offenders.append(path.name)
    assert not offenders, (
        'workflows with pull_request checks must restrict push checks to main (or the standing integration wrapper to integration): '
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


def _standalone_reference_args(workflow_text):
    workflow = yaml.safe_load(workflow_text)
    steps = workflow["jobs"]["tests"]["steps"]
    named = [step for step in steps if step.get("name") == STANDALONE_READ_STORE_STEP]
    if len(named) != 1:
        return [], [f"{STANDALONE_READ_STORE_STEP}: expected one step, found {len(named)}"]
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
                    return [], [f"{STANDALONE_READ_STORE_STEP}: unterminated pytest command continuation"]
                line = line[:-1] + continuation
            try:
                words = shlex.split(line, comments=True)
            except ValueError as error:
                return [], [f"{STANDALONE_READ_STORE_STEP}: invalid pytest command: {error}"]
            commands.append(words[4:])
    if len(commands) != 1:
        return [], [f"{STANDALONE_READ_STORE_STEP}: expected one reference pytest invocation, found {len(commands)}"]
    return commands[0], []


def _is_reference_test_path(path):
    parsed = PurePosixPath(path)
    return (
        not parsed.is_absolute() and str(parsed) == path
        and len(parsed.parts) >= 2 and parsed.parts[0] == "tests"
        and ".." not in parsed.parts and parsed.name.startswith("test_")
        and parsed.suffix == ".py"
    )


def _tracked_reference_files(paths):
    # Literal paths only: no wildcard or pathspec expansion, no repo-wide
    # discovery. Check the actual invocation's tracked and existing files.
    candidates = sorted({path for path in paths if _is_reference_test_path(path)})
    if not candidates:
        return set()
    tracked = subprocess.check_output(
        ["git", "--literal-pathspecs", "ls-files", "-z", "--", *candidates],
        cwd=ROOT,
    ).decode().split("\0")
    return {path for path in tracked if path and (ROOT / path).is_file()
            and not (ROOT / path).is_symlink()}


def _draft_reference_offenders(workflow_text, tracked_files=None):
    paths, errors = _standalone_reference_args(workflow_text)
    if errors:
        return errors
    counts = Counter(paths)
    if tracked_files is None:
        tracked_files = _tracked_reference_files(paths)
    required = set(DRAFT_READ_REFERENCE_PATHS)
    offenders = [
        f"{STANDALONE_READ_STORE_STEP}: {path}: expected exactly one argument, found {counts[path]}"
        for path in DRAFT_READ_REFERENCE_PATHS
        if counts[path] != 1
    ]
    offenders.extend(
        f"{STANDALONE_READ_STORE_STEP}: {path}: expected exactly one argument, found {count}"
        for path, count in counts.items()
        if path not in required and count != 1
    )
    offenders.extend(
        f"{STANDALONE_READ_STORE_STEP}: {path}: expected an existing tracked test file"
        for path in counts
        if not _is_reference_test_path(path) or path not in tracked_files
    )
    return offenders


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


def test_standalone_read_store_guard_reports_duplicate_non_draft_reference():
    workflow = (WORKFLOW_DIR / "public-build.yml").read_text()
    paths, errors = _standalone_reference_args(workflow)
    assert not errors
    path = next(path for path in paths if path not in DRAFT_READ_REFERENCE_PATHS)
    modified = workflow.replace(path, f"{path} {path}", 1)
    assert _draft_reference_offenders(modified) == [
        f"{STANDALONE_READ_STORE_STEP}: {path}: expected exactly one argument, found 2"
    ]


def test_standalone_read_store_guard_reports_unresolved_reference():
    workflow = (WORKFLOW_DIR / "public-build.yml").read_text()
    paths, errors = _standalone_reference_args(workflow)
    assert not errors
    path = next(path for path in paths if path not in DRAFT_READ_REFERENCE_PATHS)
    missing = "tests/test_rust_missing_reference_guard_fixture.py"
    assert not (ROOT / missing).exists()
    modified = workflow.replace(path, missing, 1)
    assert _draft_reference_offenders(modified) == [
        f"{STANDALONE_READ_STORE_STEP}: {missing}: expected an existing tracked test file"
    ]


def test_standalone_read_store_guard_does_not_accept_untracked_existing_file():
    workflow = (WORKFLOW_DIR / "public-build.yml").read_text()
    paths, errors = _standalone_reference_args(workflow)
    assert not errors
    path = next(path for path in paths if path not in DRAFT_READ_REFERENCE_PATHS)
    tracked = _tracked_reference_files(paths)
    assert path in tracked and (ROOT / path).is_file()
    # Synthetic index result: file still exists, but it would not be part of
    # the hosted checkout. Existence alone must not satisfy the guard.
    assert _draft_reference_offenders(workflow, tracked - {path}) == [
        f"{STANDALONE_READ_STORE_STEP}: {path}: expected an existing tracked test file"
    ]
