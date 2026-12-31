"""Actual closed SQLite source snapshot; no service, Docker or live DB."""
import hashlib
import os
from pathlib import Path
import sqlite3

import pytest

from scripts import native_writer_cutover as cutover


def fixture(tmp_path):
    source_dir = tmp_path / "source"
    source_dir.mkdir(mode=0o700)
    source = source_dir / "userio.sqlite3"
    with sqlite3.connect(source) as db:
        db.execute("CREATE TABLE items(value TEXT)")
        db.execute("INSERT INTO items VALUES('fictional')")
    source.chmod(0o600)
    destination = tmp_path / "backup"
    destination.mkdir(mode=0o700)
    plan = cutover.NativeWriterPlan("a"*64,"b"*64,"sha256:"+"c"*64,"sha256:"+"d"*64,str(source_dir),"e"*40)
    return plan, source, destination


def test_frozen_source_exact_copy_and_readback(tmp_path):
    plan, source, destination = fixture(tmp_path)
    before = source.read_bytes()
    checks = []
    snapshot = cutover.snapshot_frozen_legacy_source(plan, destination, lambda: checks.append("exclusive"))
    assert len(checks) >= 2
    assert snapshot.backup.digest == hashlib.sha256(before).hexdigest()
    assert snapshot.backup.size == len(before)
    assert source.read_bytes() == before
    assert snapshot.backup.file_identity != (source.stat().st_dev, source.stat().st_ino)
    assert snapshot.separate_device == (source.stat().st_dev != destination.stat().st_dev)
    target = destination / "frozen-legacy.sqlite3"
    assert target.stat().st_mode & 0o777 == 0o600
    with sqlite3.connect(f"file:{target}?mode=ro", uri=True) as db:
        assert db.execute("SELECT value FROM items").fetchall() == [("fictional",)]
    assert cutover.verify_frozen_legacy_source(plan, snapshot, lambda: None)
    with pytest.raises(RuntimeError):
        cutover.snapshot_frozen_legacy_source(plan, destination, lambda: None)
    assert target.read_bytes() == before


def test_refuse_sidecar_hardlink_and_failed_exclusive_observation(tmp_path):
    plan, source, destination = fixture(tmp_path)
    sidecar = Path(str(source) + "-wal")
    sidecar.write_bytes(b"fictional")
    with pytest.raises(RuntimeError):
        cutover.snapshot_frozen_legacy_source(plan, destination, lambda: None)
    sidecar.unlink()
    alias = source.with_name("alias.sqlite3")
    os.link(source, alias)
    with pytest.raises(RuntimeError):
        cutover.snapshot_frozen_legacy_source(plan, destination, lambda: None)
    alias.unlink()
    def refuse():
        raise RuntimeError("another writer")
    with pytest.raises(RuntimeError):
        cutover.snapshot_frozen_legacy_source(plan, destination, refuse)
    assert not list(destination.iterdir())


def test_changed_origin_after_snapshot_refuses_rollback(tmp_path):
    plan, source, destination = fixture(tmp_path)
    snapshot = cutover.snapshot_frozen_legacy_source(plan, destination, lambda: None)
    with sqlite3.connect(source) as db:
        db.execute("INSERT INTO items VALUES('changed')")
    with pytest.raises(RuntimeError):
        cutover.verify_frozen_legacy_source(plan, snapshot, lambda: None)
    assert (destination / "frozen-legacy.sqlite3").is_file()
