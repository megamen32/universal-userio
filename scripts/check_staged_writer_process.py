"""Actual operator-selected restore/staged migration, fictional closed backup only."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import sqlite3
import subprocess
import tempfile


def check(binary: Path) -> None:
    with tempfile.TemporaryDirectory(prefix="userio-staged-writer-") as raw:
        root = Path(raw).resolve()
        source, stage, evidence, wrong_stage = [root / n for n in ("source", "stage", "evidence", "wrong")]
        for directory in (source, stage, evidence, wrong_stage):
            directory.mkdir(mode=0o700)
        backup = source / "closed-backup.sqlite3"
        with sqlite3.connect(backup) as db:
            db.executescript("CREATE TABLE fixture(value TEXT); INSERT INTO fixture VALUES('fictional'); PRAGMA user_version=17;")
        db.close()
        backup.chmod(0o600)
        digest = hashlib.sha256(backup.read_bytes()).hexdigest()

        def run(selected_digest, destination=stage):
            return subprocess.run(
                [str(binary), "--rehearse-staged-writer", str(backup), selected_digest,
                 str(destination), str(evidence)],
                capture_output=True, text=True, timeout=30, check=False,
                env={**os.environ, "USERIO_DB_PATH": str(root / "must-not-open.sqlite3")},
            )

        invalid = run("0" * 64, wrong_stage)
        assert invalid.returncode != 0 and not list(wrong_stage.iterdir())
        good = run(digest)
        assert good.returncode == 0, (good.returncode, good.stderr, good.stdout)
        receipt = json.loads(good.stdout)
        assert receipt["status"] == "incomplete" and receipt["writer_activated"] is False
        assert receipt["schema_marker"] == 17 and "WritableCustody" in receipt["missing"]
        candidate = stage / "native-writer-restore.sqlite3"
        assert candidate.is_file()
        with sqlite3.connect(f"{candidate.as_uri()}?mode=ro", uri=True) as db:
            assert db.execute("SELECT value FROM fixture").fetchall() == [("fictional",)]
            assert db.execute("SELECT count(*) FROM sqlite_schema WHERE name IN ('users','conversations')").fetchone() == (0,)
            assert db.execute("PRAGMA user_version").fetchone() == (17,)
        db.close()
        assert (evidence / "backup-1.sqlite3").is_file() and (evidence / "receipt-1.json").is_file()
        before = candidate.read_bytes()
        duplicate = run(digest)
        assert duplicate.returncode != 0 and candidate.read_bytes() == before
        assert hashlib.sha256(backup.read_bytes()).hexdigest() == digest
        assert not (root / "must-not-open.sqlite3").exists()


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--binary", required=True, type=Path)
    check(parser.parse_args().binary.resolve())
