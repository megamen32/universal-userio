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


def test_exact_open_writer_fd_inventory(tmp_path):
    from scripts import native_writer_promotion as promotion
    _, source, _ = fixture(tmp_path)
    proc = tmp_path / "proc"
    fd = proc / "123" / "fd"
    fd.mkdir(parents=True)
    info = fd.parent / "fdinfo"
    info.mkdir()
    (fd / "7").symlink_to(source)
    (info / "7").write_text("pos:\t0\nflags:\t0100000\n")
    promotion.reject_open_legacy_writer(source, proc=proc)
    (info / "7").write_text("pos:\t0\nflags:\t0100002\n")
    with pytest.raises(RuntimeError, match="writer"):
        promotion.reject_open_legacy_writer(source, proc=proc)
    (info / "7").write_text("flags:\tnot-octal\n")
    with pytest.raises(RuntimeError):
        promotion.reject_open_legacy_writer(source, proc=proc)


def test_real_docker_role_stop_order_and_pre_candidate_rollback(tmp_path):
    from scripts import native_writer_promotion as promotion
    plan, source, destination = fixture(tmp_path)
    receipt = tmp_path / "receipts"
    receipt.mkdir(mode=0o700)
    state = {"userio-backend":True,"userio-voice":True}
    actions = []
    def inspect(*names):
        rows = []
        for name in names:
            if name in (plan.backend_id,plan.voice_id):
                name = "userio-backend" if name == plan.backend_id else "userio-voice"
            backend = name == "userio-backend"
            running = state[name]
            rows.append({"Name":"/"+name,"Id":plan.backend_id if backend else plan.voice_id,
                "Image":plan.backend_image if backend else plan.voice_image,
                "State":{"Running":running,"Status":"running" if running else "exited","ExitCode":0,"Pid":42 if running else 0},
                "Mounts":[{"Type":"bind","Source":plan.shared_mount,"Destination":cutover.DB_DESTINATION,"RW":True},
                           {"Type":"bind","Source":"/run/agentcall","Destination":"/run/agentcall","RW":True}]})
        return rows
    def run(argv,**kw):
        actions.append(tuple(argv))
        if argv[:2] == ["docker","ps"]:
            return "\n".join(plan.backend_id if p=="userio-backend" else plan.voice_id for p,v in state.items() if v)
        if argv[:2] in (["docker","stop"],["docker","start"]):
            name="userio-backend" if argv[-1]==plan.backend_id else "userio-voice"
            state[name] = argv[1]=="start"
            return argv[-1]
        raise AssertionError(argv)
    draining = False
    def maintenance(action):
        nonlocal draining
        actions.append(("voice",action))
        if action in ("drain","open"):
            draining = action == "drain"
        return {"ok":True,"draining":draining,"safe":draining,"admissions":0,"audio":0,"prepared":0}
    fence = promotion.LegacyFrozenFence(plan, receipt, inspect=inspect, run=run,
        maintenance=maintenance, idle=lambda: actions.append(("idle",)),
        writer_check=lambda path: None, health=lambda: actions.append(("health",)))
    frozen = fence.freeze(destination)
    assert frozen.backup.digest == hashlib.sha256(source.read_bytes()).hexdigest()
    assert state == {"userio-backend":False,"userio-voice":False}
    assert [a for a in actions if len(a)>1 and a[1]=="stop"] == [
        ("docker","stop","--time","40",plan.voice_id),("docker","stop","--time","40",plan.backend_id)]
    fence.rollback_before_candidate(frozen)
    assert state == {"userio-backend":True,"userio-voice":True}
    assert [a for a in actions if len(a)>1 and a[1]=="start"] == [
        ("docker","start",plan.backend_id),("docker","start",plan.voice_id)]
    assert actions[-2:] == [("health",),("voice","open")]
    assert (receipt/"legacy-restarted.json").is_file()


def test_stage_only_candidate_never_admits_promotion(tmp_path, monkeypatch):
    from scripts import native_writer_promotion as promotion
    plan, _, _ = fixture(tmp_path)
    receipt = tmp_path / "candidate"
    receipt.mkdir(mode=0o700)
    value = {"status":"stage_candidate_running","runtime_activation":"stage_only","production_ready":False,
             "revision":plan.revision,"image_id":"sha256:"+"f"*64,"container_id":"1"*64,
             "binary_sha256":"2"*64,"source_backup_sha256":"3"*64,
             "activation_intent_sha256":"4"*64,"activated_receipt_sha256":"5"*64,"loopback_port":19000}
    cutover._write_private_receipt(receipt,"candidate-receipt.json",value)
    monkeypatch.setattr(promotion.candidate,"_inspect",lambda *_:pytest.fail("stage-only receipt cannot reach Docker inspection"))
    with pytest.raises(RuntimeError,match="full native"):
        promotion.verify_promotion_preflight(plan,receipt,repo=tmp_path,git_argv=lambda *args:None)
