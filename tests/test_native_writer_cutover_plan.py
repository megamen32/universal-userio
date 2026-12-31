"""Dry-run release integration and fictional orchestration; never live Docker/DB."""
import importlib.util
import json
import os
import shutil
import sqlite3
import subprocess
import sys
from pathlib import Path
import pytest

ROOT=Path(__file__).resolve().parents[1]
BACKEND="a"*64
VOICE="b"*64
REVISION="c"*40
PRIVATE_SOURCE="/fictional/private/shared-volume"

def load_module():
    spec=importlib.util.spec_from_file_location("scripts.native_writer_cutover_fixture",ROOT/"scripts/native_writer_cutover.py")
    module=importlib.util.module_from_spec(spec)
    sys.modules[spec.name]=module
    sys.path.insert(0, str(ROOT))
    try:
        spec.loader.exec_module(module)
    finally:
        sys.path.pop(0)
    return module

def container(role, identity, source=PRIVATE_SOURCE):
    return {"Name":"/"+role,"Id":identity,"Image":"sha256:"+"d"*64,
            "State":{"Running":True},
            "Mounts":[{"Type":"bind","Source":source,"Destination":"/var/lib/universal-userio","RW":True}],
            "Config":{"Env":["PRIVATE_FIXTURE_SECRET=never-print"]}}

def baseline():
    return {"backend":container("userio-backend",BACKEND),
            "others":{"userio-voice":container("userio-voice",VOICE),"userio-frontend":{}}}

def test_dry_run_cli_reads_only_protected_old_receipt_and_never_grants(tmp_path):
    receipt=tmp_path/"receipt"
    receipt.mkdir(mode=0o700)
    path=receipt/"baseline.json"
    path.write_text(json.dumps(baseline()))
    path.chmod(0o600)
    cmd=[sys.executable,str(ROOT/"scripts/container_release.py"),"native-writer-cutover-plan",
         "--revision",REVISION,"--expected-container",BACKEND,
         "--receipt-directory",str(receipt)]
    denied=subprocess.run(cmd,capture_output=True,text=True,timeout=10)
    assert denied.returncode!=0
    dry=subprocess.run([*cmd,"--dry-run"],capture_output=True,text=True,timeout=10)
    assert dry.returncode==0,dry.stderr
    result=json.loads(dry.stdout)
    assert result["status"]=="dry_run_only"
    assert result["runtime_activation"]=="unavailable"
    assert result["writer_roles"]==["userio-backend","userio-voice"]
    assert PRIVATE_SOURCE not in dry.stdout and "PRIVATE_FIXTURE_SECRET" not in dry.stdout
    assert path.read_text()==json.dumps(baseline())
    path.chmod(0o644)
    assert subprocess.run([*cmd,"--dry-run"],capture_output=True,text=True,timeout=10).returncode!=0
    path.unlink()
    real=receipt/"real.json"
    real.write_text(json.dumps(baseline()))
    real.chmod(0o600)
    path.symlink_to(real)
    assert subprocess.run([*cmd,"--dry-run"],capture_output=True,text=True,timeout=10).returncode!=0

def test_exact_shared_volume_and_roles_required():
    mod=load_module()
    plan=mod.plan_from_baseline(baseline(),expected_container=BACKEND,target_revision=REVISION)
    assert plan.backend_id==BACKEND and plan.voice_id==VOICE
    for change in ("foreign","missing_voice","read_only","duplicate","other_volume","shadowed_file"):
        receipt=baseline()
        expected=BACKEND
        if change=="foreign": expected="e"*64
        elif change=="missing_voice": del receipt["others"]["userio-voice"]
        elif change=="read_only": receipt["others"]["userio-voice"]["Mounts"][0]["RW"]=False
        elif change=="duplicate": receipt["backend"]["Mounts"]*=2
        elif change=="shadowed_file":
            receipt["backend"]["Mounts"].append({"Type":"bind","Source":"/fictional/other.db","Destination":"/var/lib/universal-userio/userio.sqlite3","RW":True})
        else: receipt["others"]["userio-voice"]=container("userio-voice",VOICE,"/fictional/other")
        with pytest.raises(RuntimeError):
            mod.plan_from_baseline(receipt,expected_container=expected,target_revision=REVISION)

def test_fixture_simulation_orders_drain_backup_restore_and_staged_native():
    mod=load_module(); plan=mod.plan_from_baseline(baseline(),expected_container=BACKEND,target_revision=REVISION)
    called=[]
    def runner(step):
        called.append(step)
        return mod.SimulationOutcome.OBSERVED
    result=mod.simulate_only(plan,runner)
    assert result["status"]=="simulation_only"
    for a,b in (
        ("drain_backend_ingress","stop_backend_exact"),
        ("drain_voice_ingress_and_calls","stop_voice_exact"),
        ("stop_backend_exact","prove_no_other_writers"),
        ("stop_voice_exact","prove_no_other_writers"),
        ("prove_no_other_writers","create_independent_backup"),
        ("create_independent_backup","verify_restore_drill"),
        ("verify_restore_drill","stage_isolated_native_uid_path"),
        ("stage_isolated_native_uid_path","verify_native_private_path"),
        ("verify_native_private_path","start_same_open_native_candidate"),
        ("verify_full_native_contract","switch_ingress_after_operator_acceptance"),
    ):
        assert called.index(a)<called.index(b)
    assert result["runtime_activation"]=="unavailable"

def test_fixture_simulation_refusal_before_candidate_and_unknown_start_fail_closed():
    mod=load_module(); plan=mod.plan_from_baseline(baseline(),expected_container=BACKEND,target_revision=REVISION)
    for step in ("stop_voice_exact","verify_restore_drill","start_same_open_native_candidate"):
        called=[]
        def runner(current):
            called.append(current)
            return mod.SimulationOutcome.UNKNOWN if current==step else mod.SimulationOutcome.OBSERVED
        result=mod.simulate_only(plan,runner)
        assert result["status"]=="simulation_blocked"
        assert called[-1]==step
        assert "switch_ingress_after_operator_acceptance" not in called
        recovery=result["conditional_recovery"]
        assert recovery[0]=="inspect_exact_role_states_and_reconcile_intent"
        if step=="start_same_open_native_candidate":
            assert "preserve_original_and_candidate_databases" in recovery
            assert "restore_legacy_backend_and_voice_exact" not in recovery
        else:
            assert "verify_original_database_unchanged" in recovery
            assert "restore_legacy_backend_and_voice_exact" in recovery

def test_real_fictional_backup_restore_copy_check_refuses_mismatch_and_alias(tmp_path):
    mod=load_module()
    backup=tmp_path/"backup.sqlite"; restore=tmp_path/"restore.sqlite"
    with sqlite3.connect(backup) as db:
        db.execute("CREATE TABLE fixture_only(id INTEGER PRIMARY KEY)")
        db.execute("INSERT INTO fixture_only VALUES(1)")
    backup.chmod(0o600)
    shutil.copyfile(backup,restore)
    restore.chmod(0o600)
    proof=mod.inspect_restore_copy(backup,restore)
    assert proof.backup.digest==proof.restore.digest
    assert proof.backup.file_identity!=proof.restore.file_identity
    with pytest.raises(RuntimeError): mod.inspect_restore_copy(backup,backup)
    with sqlite3.connect(restore) as db: db.execute("INSERT INTO fixture_only VALUES(2)")
    with pytest.raises(RuntimeError): mod.inspect_restore_copy(backup,restore)
    restore.unlink(); restore.symlink_to(backup)
    with pytest.raises(RuntimeError): mod.inspect_restore_copy(backup,restore)


def test_real_fictional_restore_drill_is_exclusive_durable_and_retry_refusal(tmp_path):
    mod=load_module()
    backup_dir=tmp_path/"backup"
    restore_dir=tmp_path/"isolated-restore"
    backup_dir.mkdir(mode=0o700)
    restore_dir.mkdir(mode=0o700)
    backup=backup_dir/"fictional-backup.sqlite"
    with sqlite3.connect(backup) as db:
        db.execute("CREATE TABLE fixture_only(id INTEGER PRIMARY KEY)")
        db.execute("INSERT INTO fixture_only VALUES(1)")
    backup.chmod(0o600)
    before=backup.read_bytes()
    receipt=mod.restore_drill(backup,restore_dir)
    target=restore_dir/"native-writer-restore.sqlite3"
    assert target.read_bytes()==before
    assert target.stat().st_mode & 0o777==0o600
    assert receipt.backup.digest==receipt.restore.digest
    with pytest.raises(RuntimeError): mod.restore_drill(backup,restore_dir)
    assert backup.read_bytes()==before and target.read_bytes()==before
    with pytest.raises(RuntimeError): mod.restore_drill(backup,backup_dir)


def test_operator_stage_rehearsal_requires_real_closed_backup_binary_and_receipt(tmp_path, monkeypatch):
    import hashlib
    mod = load_module()
    for name in ("source", "stage", "evidence", "binary"):
        (tmp_path / name).mkdir(mode=0o700)
    backup = tmp_path / "source" / "fictional.sqlite"
    with sqlite3.connect(backup) as db:
        db.execute("CREATE TABLE fixture_only(id INTEGER PRIMARY KEY)")
        db.execute("PRAGMA user_version=7")
    db.close()
    backup.chmod(0o600)
    digest = hashlib.sha256(backup.read_bytes()).hexdigest()
    binary = tmp_path / "binary" / "native"
    binary.write_bytes(b"\x7fELFfictional")
    binary.chmod(0o755)
    binary_digest = hashlib.sha256(binary.read_bytes()).hexdigest()
    manifest = tmp_path / "binary" / "manifest.txt"
    manifest.write_text("sqlite_binding=libsqlite3-sys@0.35.0\nsqlite_linkage=static\nsqlite_runtime_metadata=compatible\nnative_server_sha256=" + binary_digest + "\n")
    manifest.chmod(0o600)
    plan = mod.plan_from_baseline(baseline(), expected_container=BACKEND, target_revision=REVISION)
    called = []

    def fixture_run(args, **kw):
        called.append(args)
        assert args[1] == "--rehearse-staged-writer"
        assert not kw["env"].get("USERIO_DB_PATH")
        stage = tmp_path / "stage" / "native-writer-restore.sqlite3"
        checked = tmp_path / "evidence" / "backup-1.sqlite3"
        for target in (stage, checked):
            shutil.copyfile(backup, target)
            target.chmod(0o600)
        with sqlite3.connect(checked) as db:
            pages = db.execute("PRAGMA page_count").fetchone()[0]
            page_size = db.execute("PRAGMA page_size").fetchone()[0]
        receipt = tmp_path / "evidence" / "receipt-1.json"
        receipt.write_text(json.dumps({"version": 1, "backup": checked.name, "backup_sha256": digest,
                                       "bytes": checked.stat().st_size, "page_count": pages, "page_size": page_size,
                                       "quick_check": ["ok"]}))
        receipt.chmod(0o600)
        return subprocess.CompletedProcess(args, 0, json.dumps({"status":"incomplete","writer_activated":False,
            "schema_marker":7, "missing":["WritableCustody"]}), "")

    monkeypatch.setattr(subprocess, "run", fixture_run)
    kwargs = dict(binary=binary, binary_manifest=manifest, binary_sha256=binary_digest, backup=backup,
                  backup_sha256=digest, stage_directory=tmp_path / "stage", evidence_directory=tmp_path / "evidence")
    with pytest.raises(RuntimeError):
        mod.run_staged_writer_rehearsal(plan, **{**kwargs, "backup_sha256": "0"*64})
    assert not called
    result = mod.run_staged_writer_rehearsal(plan, **kwargs)
    assert result["runtime_activation"] == "unavailable"
    assert result["revision"] == REVISION and result["schema_marker"] == 7
    receipt = tmp_path / "evidence" / "rehearsal-receipt.json"
    assert receipt.stat().st_mode & 0o777 == 0o600
    assert json.loads(receipt.read_text())["binary_sha256"] == binary_digest
    with pytest.raises(RuntimeError):
        mod.run_staged_writer_rehearsal(plan, **kwargs)
    assert len(called) == 1


def test_activation_requires_exact_prior_rehearsal_before_fresh_stage(tmp_path, monkeypatch):
    import hashlib
    mod = load_module()
    for name in ("source", "prior", "stage", "evidence", "binary"):
        (tmp_path / name).mkdir(mode=0o700)
    backup = tmp_path / "source" / "fictional.sqlite"
    with sqlite3.connect(backup) as db:
        db.execute("CREATE TABLE fixture_only(id INTEGER PRIMARY KEY)")
    db.close()
    backup.chmod(0o600)
    digest = hashlib.sha256(backup.read_bytes()).hexdigest()
    prior = tmp_path / "prior"
    checked = prior / "backup-1.sqlite3"
    shutil.copyfile(backup, checked)
    checked.chmod(0o600)
    with sqlite3.connect(checked) as db:
        pages=db.execute("PRAGMA page_count").fetchone()[0]
        page_size=db.execute("PRAGMA page_size").fetchone()[0]
    native_receipt=prior/"receipt-1.json"
    native_receipt.write_text(json.dumps({"version":1,"backup":checked.name,"backup_sha256":digest,
        "bytes":checked.stat().st_size,"page_count":pages,"page_size":page_size,"quick_check":["ok"]}))
    native_receipt.chmod(0o600)
    binary = tmp_path / "binary" / "native"
    binary.write_bytes(b"\x7fELFfictional")
    binary.chmod(0o755)
    binary_digest = hashlib.sha256(binary.read_bytes()).hexdigest()
    manifest = tmp_path / "binary" / "manifest.txt"
    manifest.write_text("sqlite_binding=libsqlite3-sys@0.35.0\nsqlite_linkage=static\nsqlite_runtime_metadata=compatible\nnative_server_sha256=" + binary_digest + "\n")
    manifest.chmod(0o600)
    receipt = prior / "rehearsal-receipt.json"
    old = {"status":"rehearsed_only","runtime_activation":"unavailable","revision":REVISION,
           "binary_sha256":binary_digest,"source_backup_sha256":digest,"stage_backup_sha256":digest,
           "schema_marker":0,"missing":["OwnerBootstrapAndLegacyConversion","WritableCustody"],
           "backend_id":BACKEND,"voice_id":VOICE}
    receipt.write_text(json.dumps(old))
    receipt.chmod(0o600)
    plan = mod.plan_from_baseline(baseline(), expected_container=BACKEND,target_revision=REVISION)
    called=[]
    def fixture_exec(fd,args,env):
        called.append(args)
        assert isinstance(fd,int)
        assert args[1]=="--serve-staged-writer"
        assert env["USERIO_API_TOKEN"]=="fictional-stage-service"
        assert "USERIO_DB_PATH" not in env
        raise RuntimeError("fixture exec")
    monkeypatch.setattr(os,"execve",fixture_exec)
    monkeypatch.setenv("USERIO_API_TOKEN","fictional-stage-service")
    kwargs = dict(binary=binary,binary_manifest=manifest,binary_sha256=binary_digest,backup=backup,
                  backup_sha256=digest,stage_directory=tmp_path/"stage",evidence_directory=tmp_path/"evidence",
                  rehearsal_evidence_directory=prior,port=0)
    with pytest.raises(RuntimeError):
        mod.activate_staged_writer_from_rehearsal(plan,**kwargs)
    assert not called and not list((tmp_path/"evidence").iterdir())
    old["missing"]=["WritableCustody"]
    receipt.write_text(json.dumps(old))
    with pytest.raises(RuntimeError,match="fixture exec"):
        mod.activate_staged_writer_from_rehearsal(plan,**kwargs)
    assert len(called)==1
    intent=tmp_path/"evidence"/"activation-intent.json"
    assert intent.stat().st_mode & 0o777==0o600
    intent_body=json.loads(intent.read_text())
    assert intent_body["runtime_activation"]=="stage_only"
    assert intent_body["rehearsal_sha256"]==hashlib.sha256(receipt.read_bytes()).hexdigest()
    assert called[0][-3]==hashlib.sha256(intent.read_bytes()).hexdigest()
    with pytest.raises(RuntimeError):
        mod.activate_staged_writer_from_rehearsal(plan,**kwargs)
    assert len(called)==1
