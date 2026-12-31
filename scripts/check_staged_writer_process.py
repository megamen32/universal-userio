"""Actual operator-selected restore/staged migration, fictional closed backup only."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import sqlite3
import subprocess
import sys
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

        # Same actual native process through the existing release operator
        # entrypoint, with protected historical baseline and pinned digest.
        receipt_dir, stage2, evidence2 = [root / n for n in ("baseline", "stage2", "evidence2")]
        for directory in (receipt_dir, stage2, evidence2):
            directory.mkdir(mode=0o700)
        backend, voice, revision = "a"*64, "b"*64, "c"*40
        def container(role, identity):
            return {"Name":"/"+role,"Id":identity,"Image":"sha256:"+"d"*64,
                    "State":{"Running":True},
                    "Mounts":[{"Type":"bind","Source":"/fictional/live-volume",
                               "Destination":"/var/lib/universal-userio","RW":True}]}
        manifest = root / "candidate-manifest.txt"
        binary_digest = hashlib.sha256(binary.read_bytes()).hexdigest()
        manifest.write_text("sqlite_binding=libsqlite3-sys@0.35.0\nsqlite_linkage=static\nsqlite_runtime_metadata=compatible\nnative_server_sha256=" + binary_digest + "\n")
        manifest.chmod(0o600)
        baseline = receipt_dir / "baseline.json"
        baseline.write_text(json.dumps({"backend":container("userio-backend",backend),
            "others":{"userio-voice":container("userio-voice",voice)}}))
        baseline.chmod(0o600)
        wrapper = Path(__file__).resolve().with_name("container_release.py")
        wrapped = subprocess.run([sys.executable, str(wrapper), "native-writer-rehearsal",
            "--revision", revision, "--expected-container", backend, "--receipt-directory", str(receipt_dir),
            "--native-binary", str(binary), "--native-binary-manifest", str(manifest),
            "--native-binary-sha256", binary_digest, "--closed-backup", str(backup),
            "--closed-backup-sha256", digest, "--stage-directory", str(stage2), "--stage-evidence-directory", str(evidence2)],
            capture_output=True, text=True, timeout=70, check=False)
        assert wrapped.returncode == 0, (wrapped.stderr, wrapped.stdout)
        observed = json.loads(wrapped.stdout)
        assert observed["runtime_activation"] == "unavailable" and observed["revision"] == revision
        assert observed["schema_marker"] == 17 and "WritableCustody" in observed["missing"]
        durable = evidence2 / "rehearsal-receipt.json"
        assert durable.is_file() and durable.stat().st_mode & 0o777 == 0o600
        assert json.loads(durable.read_text())["binary_sha256"] == binary_digest


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--binary", required=True, type=Path)
    check(parser.parse_args().binary.resolve())
