"""SQLite connection proxy for proving store statements hold the RLock."""

import json
import os
import sys
from pathlib import Path

SOURCE_ROOT = Path(__file__).resolve().parents[1] / "src" / "universal_userio"
PROBE_ENV = "USERIO_LOCK_PROBE_REPORT"
# Shared read helpers are attributed to the module that called them.
HELPER_FILES = frozenset({"store_reads.py"})


class LockedConnection:
    def __init__(self, connection, lock, on_statement=None):
        self._real, self._store_lock, self.unlocked = connection, lock, []
        self._on_statement = on_statement

    def _check(self, sql):
        locked = self._store_lock._is_owned()
        if not locked:
            self.unlocked.append(sql)
        if self._on_statement is not None:
            self._on_statement(sql, locked)

    def execute(self, sql, *values):
        self._check(sql)
        return self._real.execute(sql, *values)

    def executemany(self, sql, values):
        self._check(sql)
        return self._real.executemany(sql, values)

    def executescript(self, sql):
        self._check(sql)
        return self._real.executescript(sql)

    def __enter__(self):
        return self._real.__enter__()

    def __exit__(self, *error):
        return self._real.__exit__(*error)

    def __getattr__(self, name):
        return getattr(self._real, name)


def first_source_frame(frame):
    """Nearest product-code frame that issued the statement, as (file, line, function)."""
    while frame is not None and (frame.f_code.co_filename == __file__
                                 or Path(frame.f_code.co_filename).name in HELPER_FILES):
        frame = frame.f_back
    if frame is None or Path(frame.f_code.co_filename).parent != SOURCE_ROOT:
        return None  # issued by test code, for example a fixture or an injected hook
    return Path(frame.f_code.co_filename).name, frame.f_lineno, frame.f_code.co_name


def report_line(sql, locked, origin):
    file, line, function = origin or ("", 0, "")
    return json.dumps({"file": file, "line": line, "function": function,
                       "locked": locked, "sql": " ".join(str(sql).split())[:160]})


def install_store_probe(report_path):
    """Wrap every SQLiteUserIOStore connection; append one JSON line per statement."""
    from universal_userio.store import SQLiteUserIOStore

    original_init = SQLiteUserIOStore.__init__

    def record(sql, locked):
        line = report_line(sql, locked, first_source_frame(sys._getframe(2)))
        with open(report_path, "a", encoding="utf-8") as report:
            report.write(line + "\n")

    def probed_init(self, *args, **kwargs):
        original_init(self, *args, **kwargs)
        self._connection = LockedConnection(self._connection, self._lock, record)

    SQLiteUserIOStore.__init__ = probed_init


def install_from_environment():
    report_path = os.environ.get(PROBE_ENV)
    if report_path:
        install_store_probe(report_path)
