"""Every statement the nine store-sharing modules send to the shared connection holds the lock.

The sweep re-runs the existing test modules of those files with the connection
probe installed, so their public functions are driven through real stores.
"""

import json
import os
import subprocess
import sys
from pathlib import Path

from connection_lock_probe import PROBE_ENV

TESTS = Path(__file__).resolve().parent
CHECKED_FILES = frozenset({
    "search.py", "semantic_index.py", "chat_export.py", "mcp_files.py",
    "messenger_relay.py", "messenger_uploads.py", "search_index.py",
    "auto_replies.py", "profile_sharing.py",
})
DRIVER_MODULES = (
    "test_search.py", "test_history_search.py", "test_search_distance_native.py",
    "test_semantic_fingerprint.py", "test_semantic_status_lock.py",
    "test_semantic_write_hotspot.py", "test_semantic_response_identity.py",
    "test_chat_export.py", "test_mcp_files.py", "test_mcp_search.py",
    "test_messenger_relay.py", "test_messenger_uploads.py",
    "test_auto_replies.py", "test_profile_sharing.py", "test_task_connection_lock.py",
)


def parse_report(text):
    return [json.loads(line) for line in text.splitlines() if line.strip()]


def unlocked_in_checked_files(records):
    return sorted({(r["file"], r["line"], r["function"], r["sql"]) for r in records
                   if not r["locked"] and r["file"] in CHECKED_FILES})


def run_drivers(report_path):
    # Drop the outer run's pytest/xdist worker variables so the inner run is plain.
    inherited = {k: v for k, v in os.environ.items() if not k.startswith("PYTEST_")}
    env = {**inherited, PROBE_ENV: str(report_path)}
    command = [sys.executable, "-m", "pytest", "-q", "-p", "no:cacheprovider",
               *(str(TESTS / name) for name in DRIVER_MODULES if (TESTS / name).exists())]
    return subprocess.run(command, cwd=TESTS.parent, env=env, capture_output=True,
                          text=True, timeout=1800)


def test_checked_files_never_use_the_shared_connection_unlocked(tmp_path):
    report_path = tmp_path / "statements.jsonl"
    run = run_drivers(report_path)
    records = parse_report(report_path.read_text() if report_path.exists() else "")
    covered = {r["file"] for r in records} & CHECKED_FILES
    assert covered == CHECKED_FILES, (sorted(CHECKED_FILES - covered), run.stdout[-3000:])
    assert unlocked_in_checked_files(records) == []
