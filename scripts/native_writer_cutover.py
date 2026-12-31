"""Native writer cutover dry-run on the existing protected release receipt.

The existing backend-only replacement keeps Config, mounts and other
containers unchanged. It cannot grant an exclusive native SQLite writer.
The dry-run remains planning-only and simulation is never a runtime
receipt. The separate operator rehearsal runs the exact native ELF on a
new isolated restored backup, records evidence and still never switches
ingress or grants an active writer.

TODO(native-writer-operator): bind an owner-authorized maintenance lease and
fresh all-writer inventory to a real exclusive drain, immutable native image
and installed binary manifest, an independent durable snapshot plus verified
restore drill, and the isolated native UID path. The current backend-only
receipt cannot supply those facts. The native process must then validate the
same-open owner, WAL, full schema migration and operation admission before
the operator can switch ingress. Never use a simulation or a backup shape
as a publisher of these facts.
"""
from contextlib import closing, contextmanager
from dataclasses import dataclass
from enum import Enum
import hashlib
import json
import os
from pathlib import Path
import re
import sqlite3
import stat

DB_DESTINATION = "/var/lib/universal-userio"
NATIVE_UID = 65532
NATIVE_GID = 65532
BASELINE_LIMIT = 4 * 1024 * 1024
HEX64 = re.compile(r"[0-9a-f]{64}")
HEX40 = re.compile(r"[0-9a-f]{40}")


@dataclass(frozen=True)
class NativeWriterPlan:
    backend_id: str
    voice_id: str
    backend_image: str
    voice_image: str
    shared_mount: str  # Private planning input, never printed in dry-run.
    revision: str


STEPS = (
    "verify_current_exact_baseline_and_owner_maintenance_lease",
    "drain_backend_ingress",
    "drain_voice_ingress_and_calls",
    "stop_voice_exact",
    "stop_backend_exact",
    "prove_no_other_writers",
    "create_independent_backup",
    "verify_restore_drill",
    "stage_isolated_native_uid_path",
    "verify_native_private_path",
    "verify_candidate_image_binary_manifest",
    "start_same_open_native_candidate",
    "verify_owner_schema_operation_admission",
    "verify_full_native_contract",
    "switch_ingress_after_operator_acceptance",
    "retain_original_database_and_rollback_receipt",
)

PRE_START_RECOVERY = (
    "inspect_exact_role_states_and_reconcile_intent",
    "verify_original_database_unchanged",
    "restore_legacy_backend_and_voice_exact",
    "verify_legacy_health_accounts_and_voice_before_reopening_ingress",
)

# Once a start is attempted its effects may be unknown. Never overwrite the
# original DB or silently reopen it against newer state.
POST_START_RECOVERY = (
    "inspect_exact_role_states_and_reconcile_intent",
    "stop_candidate_only_after_exact_identity_readback",
    "preserve_original_and_candidate_databases",
    "reconcile_native_writes_with_verified_backup_and_operator_rollback",
)

MISSING_LIVE_FACTS = (
    "fresh_owner_authorized_maintenance_lease_and_all_writer_inventory",
    "durable_independent_snapshot_and_restore_receipt_bound_to_exact_drain",
    "protected_isolated_native_uid_path_and_reviewed_binary_provenance",
    "same_open_owner_wal_migration_and_operation_admission",
    "full_native_runtime_and_rollback_acceptance",
)


def _container(observation, role, *, running=True):
    if not isinstance(observation, dict) or observation.get("Name") != "/" + role:
        raise RuntimeError("baseline role identity unavailable")
    identity, image = observation.get("Id"), observation.get("Image")
    if not isinstance(identity, str) or not HEX64.fullmatch(identity):
        raise RuntimeError("baseline container identity unavailable")
    if not isinstance(image, str) or not image.startswith("sha256:") or not HEX64.fullmatch(image[7:]):
        raise RuntimeError("baseline image identity unavailable")
    state = observation.get("State")
    if not isinstance(state, dict) or state.get("Running") is not running:
        raise RuntimeError("legacy role running state differs")
    if not running and (state.get("Status") != "exited" or state.get("ExitCode") != 0 or state.get("Pid") != 0):
        raise RuntimeError("legacy role did not exit cleanly")
    mounts = observation.get("Mounts")
    if not isinstance(mounts, list) or not all(isinstance(m, dict) for m in mounts):
        raise RuntimeError("baseline mount inventory unavailable")
    for mount in mounts:
        destination = mount.get("Destination")
        if not isinstance(destination, str) or os.path.normpath(destination) != destination:
            raise RuntimeError("baseline mount destination unavailable")
        if destination.startswith(DB_DESTINATION + "/"):
            raise RuntimeError("baseline database path is shadowed by a nested mount")
    matches = [m for m in mounts if m.get("Destination") == DB_DESTINATION]
    if len(matches) != 1:
        raise RuntimeError("baseline database mount is missing or ambiguous")
    mount = matches[0]
    source = mount.get("Source")
    if (mount.get("Type") != "bind" or mount.get("RW") is not True
            or not isinstance(source, str) or not os.path.isabs(source)
            or os.path.normpath(source) != source or "\x00" in source):
        raise RuntimeError("unsupported baseline database mount")
    return identity, image, source


def plan_from_baseline(baseline, *, expected_container, target_revision):
    """Previous release receipt is historical data, not current admission."""
    if not isinstance(target_revision, str) or not HEX40.fullmatch(target_revision):
        raise RuntimeError("exact target revision required")
    if not isinstance(baseline, dict) or not isinstance(baseline.get("others"), dict):
        raise RuntimeError("protected baseline shape unavailable")
    backend, backend_image, mount = _container(baseline.get("backend"), "userio-backend")
    voice, voice_image, voice_mount = _container(baseline["others"].get("userio-voice"), "userio-voice")
    if backend != expected_container or backend == voice or mount != voice_mount:
        raise RuntimeError("baseline container or shared volume changed")
    return NativeWriterPlan(backend, voice, backend_image, voice_image, mount, target_revision)


def read_protected_baseline(directory):
    """Bounded receipt read only. Never return or print Docker environment."""
    try:
        # Keep a directory descriptor, refuse any symlink final component.
        desc = os.open(directory, os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW | os.O_CLOEXEC)
        try:
            parent = os.fstat(desc)
            if parent.st_uid != os.geteuid() or stat.S_IMODE(parent.st_mode) != 0o700:
                raise RuntimeError("release receipt directory is not private")
            fd = os.open("baseline.json", os.O_RDONLY | os.O_NOFOLLOW | os.O_CLOEXEC, dir_fd=desc)
            with os.fdopen(fd, "rb") as stream:
                info = os.fstat(stream.fileno())
                if (not stat.S_ISREG(info.st_mode) or info.st_uid != parent.st_uid
                        or stat.S_IMODE(info.st_mode) != 0o600 or info.st_nlink != 1
                        or info.st_size > BASELINE_LIMIT):
                    raise RuntimeError("release baseline is not private")
                raw = stream.read(BASELINE_LIMIT + 1)
                if len(raw) > BASELINE_LIMIT:
                    raise RuntimeError("release baseline exceeds bound")
        finally:
            os.close(desc)
        return json.loads(raw)
    except (OSError, ValueError, UnicodeError) as error:
        raise RuntimeError("protected release baseline unavailable") from error


def dry_run_report(plan):
    return {
        "status": "dry_run_only",
        "runtime_activation": "unavailable",
        "revision": plan.revision,
        "writer_roles": ["userio-backend", "userio-voice"],
        "native_uid": NATIVE_UID,
        "native_gid": NATIVE_GID,
        "native_directory_mode": "0700",
        "native_database_mode": "0600",
        "expected_native_sidecars_at_start": [],
        "steps": list(STEPS),
        "recovery_before_candidate_start": list(PRE_START_RECOVERY),
        "recovery_after_candidate_start_attempt": list(POST_START_RECOVERY),
        "missing_live_facts": list(MISSING_LIVE_FACTS),
    }


class SimulationOutcome(Enum):
    OBSERVED = "fictional_observed"
    REFUSED = "fictional_refused"
    UNKNOWN = "fictional_unknown"


def simulate_only(plan, fixture_runner):
    """Only exercise sequence against an in-process fixture; no effect adapter.

    The CLI never accepts this runner or consumes its output. It cannot
    mint a production acceptance receipt even with every fictional success.
    """
    attempted_candidate = False
    for step in STEPS:
        if step == "start_same_open_native_candidate":
            attempted_candidate = True
        outcome = fixture_runner(step)
        if outcome is not SimulationOutcome.OBSERVED:
            return {
                "status": "simulation_blocked",
                "runtime_activation": "unavailable",
                "stopped_at": step,
                "conditional_recovery": list(POST_START_RECOVERY if attempted_candidate else PRE_START_RECOVERY),
            }
    return {"status": "simulation_only", "runtime_activation": "unavailable"}


@dataclass(frozen=True)
class ArtifactShape:
    file_identity: tuple[int, int]
    size: int
    digest: str


@dataclass(frozen=True)
class RestoreCopyShape:
    backup: ArtifactShape
    restore: ArtifactShape


def _inspect_artifact_shape(path, *, owner=None):
    """Read an already selected closed backup/restore artifact, never writer.

    The independently selected origin, storage location and snapshot
    generation remain operator facts. The read-only shape cannot prove
    those facts or authorize the native writer.
    """
    path = Path(path).absolute()
    uid = os.geteuid() if owner is None else owner[0]
    try:
        parent = path.parent.lstat()
        if (not stat.S_ISDIR(parent.st_mode) or parent.st_uid != uid
                or (owner is not None and parent.st_gid != owner[1])
                or stat.S_IMODE(parent.st_mode) != 0o700):
            raise RuntimeError("backup artifact directory is not private")
        def no_sidecars():
            for suffix in ("-wal", "-shm", "-journal"):
                if os.path.lexists(str(path) + suffix):
                    raise RuntimeError("backup artifact has SQLite sidecars")
        def facts(info):
            return (info.st_dev, info.st_ino, info.st_size, info.st_mtime_ns, info.st_ctime_ns,
                    info.st_mode, info.st_uid, info.st_gid, info.st_nlink)
        no_sidecars()
        fd = os.open(path, os.O_RDONLY | os.O_NOFOLLOW | os.O_CLOEXEC)
        with os.fdopen(fd, "rb") as stream:
            info = os.fstat(stream.fileno())
            if (not stat.S_ISREG(info.st_mode) or info.st_uid != parent.st_uid
                    or stat.S_IMODE(info.st_mode) != 0o600 or info.st_nlink != 1
                    or (owner is not None and info.st_gid != owner[1])
                    or facts(path.lstat()) != facts(info) or info.st_size <= 0):
                raise RuntimeError("backup artifact is not private")
            # Immutable is only safe on closed artifacts with no sidecars;
            # never apply it to the live origin database.
            with closing(sqlite3.connect(path.as_uri() + "?mode=ro&immutable=1", uri=True)) as db:
                if db.execute("PRAGMA quick_check").fetchall() != [("ok",)]:
                    raise RuntimeError("backup artifact quick check failed")
            digest = hashlib.sha256()
            while chunk := stream.read(1024 * 1024):
                digest.update(chunk)
            no_sidecars()
            if facts(os.fstat(stream.fileno())) != facts(info) or facts(path.lstat()) != facts(info):
                raise RuntimeError("backup artifact changed during check")
            return ArtifactShape((info.st_dev, info.st_ino),info.st_size,digest.hexdigest())
    except (OSError, sqlite3.Error) as error:
        raise RuntimeError("backup artifact unavailable") from error


def inspect_restore_copy(backup, restore):
    """Require two distinct closed files and exact bytes with quick check.

    No local comparison proves storage independence from the origin or
    the drain/restore drill's authority. Such proof is still required.
    """
    before = _inspect_artifact_shape(backup)
    after = _inspect_artifact_shape(restore)
    if (before.file_identity == after.file_identity or before.digest != after.digest
            or before.size != after.size):
        raise RuntimeError("backup and restore artifact mismatch")
    return RestoreCopyShape(before, after)


def restore_drill(backup, isolated_restore_directory):
    """Real byte-for-byte restore drill on a closed, already selected backup.

    The caller must be the future authorized operator selecting a separate
    private restoration directory. No original DB is opened or overwritten.
    Keep the exclusive new file on failure for operator reconciliation; no
    silent retry or deletion. This proves an artifact copy, not a deployment
    or independent-origin receipt.
    """
    backup = Path(backup).absolute()
    directory = Path(isolated_restore_directory).absolute()
    target_name = "native-writer-restore.sqlite3"
    expected = _inspect_artifact_shape(backup)
    try:
        dir_fd = os.open(directory, os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW | os.O_CLOEXEC)
        try:
            selected = os.fstat(dir_fd)
            backup_parent = backup.parent.lstat()
            directory_id = (selected.st_dev, selected.st_ino)
            if (selected.st_uid != os.geteuid()
                    or stat.S_IMODE(selected.st_mode) != 0o700
                    or directory_id == (backup_parent.st_dev, backup_parent.st_ino)):
                raise RuntimeError("restore drill directory is not isolated and private")
            src_fd = os.open(backup, os.O_RDONLY | os.O_NOFOLLOW | os.O_CLOEXEC)
            with os.fdopen(src_fd, "rb") as source:
                st = os.fstat(source.fileno())
                if (not stat.S_ISREG(st.st_mode) or st.st_uid != os.geteuid()
                        or stat.S_IMODE(st.st_mode) != 0o600 or st.st_nlink != 1
                        or (st.st_dev, st.st_ino) != expected.file_identity
                        or st.st_size != expected.size):
                    raise RuntimeError("backup artifact changed before restore drill")
                out_fd = os.open(
                    target_name, os.O_WRONLY | os.O_CREAT | os.O_EXCL | os.O_NOFOLLOW | os.O_CLOEXEC,
                    0o600, dir_fd=dir_fd,
                )
                with os.fdopen(out_fd, "wb") as target:
                    os.fchmod(target.fileno(), 0o600)
                    digest = hashlib.sha256()
                    while chunk := source.read(1024 * 1024):
                        target.write(chunk)
                        digest.update(chunk)
                    if digest.hexdigest() != expected.digest:
                        raise RuntimeError("backup artifact changed during restore drill")
                    target.flush()
                    os.fsync(target.fileno())
                os.fsync(dir_fd)
            now = directory.lstat()
            if (now.st_dev, now.st_ino) != directory_id:
                raise RuntimeError("restore drill directory changed")
        finally:
            os.close(dir_fd)
        checked = inspect_restore_copy(backup, directory / target_name)
        if checked.backup != expected:
            raise RuntimeError("backup artifact changed after restore drill")
        return checked
    except OSError as error:
        raise RuntimeError("restore drill unavailable; inspect existing artifacts before retry") from error


def _selected_rehearsal_path(raw, live_mount):
    path = Path(raw)
    if not path.is_absolute() or path.resolve(strict=True) != path:
        raise RuntimeError("rehearsal path is not a protected absolute selection")
    for live in (Path(live_mount), Path(live_mount).resolve(strict=False)):
        if path.is_relative_to(live) or live.is_relative_to(path):
            raise RuntimeError("rehearsal selection overlaps live shared storage")
    return path


def _private_directory(path, *, owner=None):
    info = path.lstat()
    uid = os.geteuid() if owner is None else owner[0]
    if (not stat.S_ISDIR(info.st_mode) or info.st_uid != uid or stat.S_IMODE(info.st_mode) != 0o700
            or (owner is not None and info.st_gid != owner[1])):
        raise RuntimeError("rehearsal directory is not private")
    return info.st_dev, info.st_ino


def _private_small_json(path, *, with_digest=False, owner=None):
    fd = os.open(path, os.O_RDONLY | os.O_NOFOLLOW | os.O_CLOEXEC)
    with os.fdopen(fd, "rb") as stream:
        info = os.fstat(stream.fileno())
        uid = os.geteuid() if owner is None else owner[0]
        if (not stat.S_ISREG(info.st_mode) or info.st_uid != uid or (owner is not None and info.st_gid != owner[1])
                or stat.S_IMODE(info.st_mode) != 0o600 or info.st_nlink != 1 or info.st_size > 8192):
            raise RuntimeError("native rehearsal receipt is not private")
        raw = stream.read(8193)
        def facts(info):
            return (info.st_dev,info.st_ino,info.st_mode,info.st_uid,info.st_gid,info.st_nlink,info.st_size,info.st_mtime_ns,info.st_ctime_ns)
        if len(raw) > 8192 or len(raw)!=info.st_size or facts(os.fstat(stream.fileno()))!=facts(info) or facts(path.lstat())!=facts(info):
            raise RuntimeError("native rehearsal receipt changed or exceeds bound")
        value = json.loads(raw)
        return (value, hashlib.sha256(raw).hexdigest()) if with_digest else value


@contextmanager
def _pinned_native_binary(binary, binary_manifest, binary_sha256):
    manifest_fd = os.open(binary_manifest, os.O_RDONLY | os.O_NOFOLLOW | os.O_CLOEXEC)
    with os.fdopen(manifest_fd, "rb") as stream:
        info = os.fstat(stream.fileno())
        if not stat.S_ISREG(info.st_mode) or info.st_mode & 0o022 or info.st_size > 1024:
            raise RuntimeError("native build manifest unsafe")
        raw = stream.read(1025).decode("ascii").splitlines()
    if raw != ["sqlite_binding=libsqlite3-sys@0.35.0", "sqlite_linkage=static",
               "sqlite_runtime_metadata=compatible", f"native_server_sha256={binary_sha256}"]:
        raise RuntimeError("native build manifest mismatch")

    # Execute the exact already opened, independently pinned ELF; never
    # run another pathname substituted after the digest check.
    fd = os.open(binary, os.O_RDONLY | os.O_NOFOLLOW | os.O_CLOEXEC)
    with os.fdopen(fd, "rb") as stream:
        before = os.fstat(stream.fileno())
        if (not stat.S_ISREG(before.st_mode) or stat.S_IMODE(before.st_mode) != 0o755
                or before.st_uid not in (0, os.geteuid()) or before.st_nlink != 1):
            raise RuntimeError("native binary unsafe")
        digest = hashlib.sha256()
        if stream.read(4) != b"\x7fELF":
            raise RuntimeError("native binary is not ELF")
        digest.update(b"\x7fELF")
        while chunk := stream.read(1024 * 1024):
            digest.update(chunk)
        if digest.hexdigest() != binary_sha256:
            raise RuntimeError("native binary digest mismatch")
        yield stream
        after = os.fstat(stream.fileno())
        if (before.st_dev, before.st_ino, before.st_size, before.st_mtime_ns, before.st_ctime_ns) != (
                after.st_dev, after.st_ino, after.st_size, after.st_mtime_ns, after.st_ctime_ns):
            raise RuntimeError("native binary changed during rehearsal")


def _write_private_receipt(directory, name, value, *, owner=None):
    payload = (json.dumps(value, sort_keys=True, separators=(",",":")) + "\n").encode()
    directory_fd = os.open(directory, os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW | os.O_CLOEXEC)
    try:
        info=os.fstat(directory_fd)
        if (info.st_dev,info.st_ino)!=_private_directory(directory,owner=owner):
            raise RuntimeError("stage receipt directory changed")
        fd = os.open(name, os.O_WRONLY | os.O_CREAT | os.O_EXCL | os.O_NOFOLLOW | os.O_CLOEXEC,
                     0o600, dir_fd=directory_fd)
        with os.fdopen(fd, "wb") as stream:
            if owner is not None and (info.st_uid, info.st_gid) != (os.geteuid(), os.getegid()):
                os.fchown(stream.fileno(), *owner)
            os.fchmod(stream.fileno(),0o600)
            stream.write(payload)
            stream.flush()
            os.fsync(stream.fileno())
        os.fsync(directory_fd)
    finally:
        os.close(directory_fd)
    return hashlib.sha256(payload).hexdigest()


def _validate_stage_backup(evidence_directory, expected_digest, *, owner=None):
    backed = _inspect_artifact_shape(evidence_directory / "backup-1.sqlite3", owner=owner)
    receipt = _private_small_json(evidence_directory / "receipt-1.json", owner=owner)
    if ((expected_digest is not None and backed.digest != expected_digest) or not isinstance(receipt, dict) or receipt.get("version") != 1
            or receipt.get("backup") != "backup-1.sqlite3" or receipt.get("backup_sha256") != backed.digest
            or receipt.get("bytes") != backed.size or receipt.get("quick_check") != ["ok"]
            or type(receipt.get("page_count")) is not int or type(receipt.get("page_size")) is not int
            or receipt["page_count"] * receipt["page_size"] != backed.size):
        raise RuntimeError("native staged backup receipt mismatch")
    return backed


def run_staged_writer_rehearsal(plan, *, binary, binary_manifest, binary_sha256, backup, backup_sha256,
                                stage_directory, evidence_directory):
    """Actual operator-owned stage only. No live drain, stop, switch or writer grant."""
    import subprocess
    try:
        binary, binary_manifest, backup, stage_directory, evidence_directory = (
            _selected_rehearsal_path(p, plan.shared_mount)
            for p in (binary, binary_manifest, backup, stage_directory, evidence_directory)
        )
        if not HEX64.fullmatch(binary_sha256) or not HEX64.fullmatch(backup_sha256):
            raise RuntimeError("exact binary and backup digests required")
        directories = [_private_directory(p) for p in (backup.parent, stage_directory, evidence_directory)]
        if len(set(directories)) != 3 or any(stage_directory.iterdir()) or any(evidence_directory.iterdir()):
            raise RuntimeError("isolated empty stage and evidence directories required")
        source = _inspect_artifact_shape(backup)
        if source.digest != backup_sha256 or source.size > 64 * 1024 * 1024:
            raise RuntimeError("closed backup digest or size mismatch")
        with _pinned_native_binary(binary, binary_manifest, binary_sha256) as stream:
            env = {key: os.environ[key] for key in ("USERIO_SQLITE_BUSY_TIMEOUT_MS", "USERIO_SQLITE_WAL_AUTOCHECKPOINT_PAGES",
                                                    "USERIO_SQLITE_JOURNAL_SIZE_LIMIT_BYTES") if key in os.environ}
            result = subprocess.run(
                [f"/proc/self/fd/{stream.fileno()}", "--rehearse-staged-writer", str(backup), backup_sha256,
                 str(stage_directory), str(evidence_directory)], env=env, pass_fds=(stream.fileno(),),
                capture_output=True, text=True, timeout=60, check=False,
            )
        if result.returncode != 0 or len(result.stdout) > 8192:
            raise RuntimeError("native rehearsal refused or outcome unknown; preserve artifacts")
        native = json.loads(result.stdout)
        if (not isinstance(native, dict) or set(native) != {"status", "writer_activated", "schema_marker", "missing"}
                or native["status"] != "incomplete" or native["writer_activated"] is not False
                or type(native["schema_marker"]) is not int or not isinstance(native["missing"], list)
                or not all(isinstance(item, str) for item in native["missing"])
                or "WritableCustody" not in native["missing"]):
            raise RuntimeError("native rehearsal receipt mismatch")
        if _inspect_artifact_shape(backup) != source:
            raise RuntimeError("closed source backup changed during rehearsal")
        staged = _inspect_artifact_shape(stage_directory / "native-writer-restore.sqlite3")
        staged_backup = _validate_stage_backup(evidence_directory, None)
        if len({source.file_identity, staged.file_identity, staged_backup.file_identity}) != 3:
            raise RuntimeError("native rehearsal artifact alias")
        if [_private_directory(p) for p in (backup.parent, stage_directory, evidence_directory)] != directories:
            raise RuntimeError("rehearsal directory changed")
        report = {"status": "rehearsed_only", "runtime_activation": "unavailable", "revision": plan.revision,
                  "binary_sha256": binary_sha256, "source_backup_sha256": backup_sha256,
                  "stage_backup_sha256": staged_backup.digest, "schema_marker": native["schema_marker"], "missing": native["missing"]}
        _write_private_receipt(evidence_directory, "rehearsal-receipt.json",
                               {**report, "backend_id": plan.backend_id, "voice_id": plan.voice_id})
        return report
    except (OSError, ValueError, UnicodeError, subprocess.TimeoutExpired) as error:
        raise RuntimeError("native rehearsal refused or outcome unknown; preserve artifacts") from error


def _checked_rehearsal(plan, prior, original, binary_sha256, backup_sha256, *, owner=None):
    rehearsal, rehearsal_sha256 = _private_small_json(prior / "rehearsal-receipt.json", with_digest=True,owner=owner)
    if (not isinstance(rehearsal,dict) or rehearsal.get("status")!="rehearsed_only"
            or rehearsal.get("runtime_activation")!="unavailable" or rehearsal.get("revision")!=plan.revision
            or rehearsal.get("backend_id")!=plan.backend_id or rehearsal.get("voice_id")!=plan.voice_id
            or rehearsal.get("binary_sha256")!=binary_sha256 or rehearsal.get("source_backup_sha256")!=backup_sha256
            or rehearsal.get("missing")!=["WritableCustody"] or type(rehearsal.get("schema_marker")) is not int
            or not isinstance(rehearsal.get("stage_backup_sha256"),str) or not HEX64.fullmatch(rehearsal["stage_backup_sha256"])):
        raise RuntimeError("prior exact owner-complete staged rehearsal required")
    prior_backup = _validate_stage_backup(prior,rehearsal["stage_backup_sha256"],owner=owner)
    if prior_backup.file_identity==original.file_identity:
        raise RuntimeError("prior rehearsal source aliases original backup")
    return rehearsal, rehearsal_sha256, prior_backup


def _activation_intent(plan, rehearsal, rehearsal_sha256, prior_backup, binary_sha256, backup_sha256):
    return {"status":"staged_activation_intent","runtime_activation":"stage_only","revision":plan.revision,
            "backend_id":plan.backend_id,"voice_id":plan.voice_id,"binary_sha256":binary_sha256,
            "source_backup_sha256":backup_sha256,"prior_stage_backup_sha256":prior_backup.digest,
            "rehearsal_sha256":rehearsal_sha256,"original_schema_marker":rehearsal["schema_marker"]}


def activate_staged_writer_from_rehearsal(plan, *, binary, binary_manifest, binary_sha256, backup, backup_sha256,
                                          stage_directory, evidence_directory, rehearsal_evidence_directory, port):
    """Replace this operator process with the verified native isolated-stage listener.
    Never take a deployment lease, switch ingress, stop the legacy roles or
    treat a local staged writer as a production-ready release.
    """
    try:
        binary, binary_manifest, backup, stage_directory, evidence_directory, prior = (
            _selected_rehearsal_path(p, plan.shared_mount)
            for p in (binary,binary_manifest,backup,stage_directory,evidence_directory,rehearsal_evidence_directory))
        if not HEX64.fullmatch(binary_sha256) or not HEX64.fullmatch(backup_sha256) or type(port) is not int or not 0 <= port <= 65535:
            raise RuntimeError("exact binary, backup and loopback port required")
        directories = [_private_directory(p) for p in (backup.parent, stage_directory, evidence_directory, prior)]
        if len(set(directories)) != 4 or any(stage_directory.iterdir()) or any(evidence_directory.iterdir()):
            raise RuntimeError("fresh isolated activation directories required")
        original = _inspect_artifact_shape(backup)
        if original.digest != backup_sha256 or original.size > 64 * 1024 * 1024:
            raise RuntimeError("closed backup digest or size mismatch")
        rehearsal, rehearsal_sha256, prior_backup = _checked_rehearsal(plan,prior,original,binary_sha256,backup_sha256)
        keys=("USERIO_API_TOKEN","USERIO_TRUSTED_PROXY_TOKEN","USERIO_AUTO_ACCOUNT_HOSTS","USERIO_INBOUND_CONNECTORS",
              "USERIO_SQLITE_BUSY_TIMEOUT_MS","USERIO_SQLITE_WAL_AUTOCHECKPOINT_PAGES","USERIO_SQLITE_JOURNAL_SIZE_LIMIT_BYTES")
        env={key:os.environ[key] for key in keys if key in os.environ}
        if not env.get("USERIO_API_TOKEN","").strip():
            raise RuntimeError("selected operator stage service authentication unavailable")
        with _pinned_native_binary(binary,binary_manifest,binary_sha256) as stream:
            if _inspect_artifact_shape(backup)!=original or [_private_directory(p) for p in (backup.parent,stage_directory,evidence_directory,prior)]!=directories:
                raise RuntimeError("selected activation source changed")
            intent = _activation_intent(plan,rehearsal,rehearsal_sha256,prior_backup,binary_sha256,backup_sha256)
            intent_digest=_write_private_receipt(evidence_directory,"activation-intent.json",intent)
            os.execve(stream.fileno(), [str(binary),"--serve-staged-writer",str(backup),backup_sha256,
                      str(stage_directory),str(evidence_directory),intent_digest,"--port",str(port)],env)
            raise RuntimeError("native activation failed to replace process; preserve artifacts")
    except (OSError,ValueError,UnicodeError) as error:
        raise RuntimeError("staged activation refused or outcome unknown; preserve artifacts") from error


@dataclass(frozen=True)
class FrozenLegacySnapshot:
    """Exact closed origin and separately installed immutable copy facts."""
    source_facts: tuple
    backup: ArtifactShape
    separate_device: bool


def _frozen_source(plan):
    directory = Path(plan.shared_mount)
    path = directory / "userio.sqlite3"  # existing deployed process contract
    if not directory.is_absolute() or path.resolve(strict=True) != path:
        raise RuntimeError("legacy database path is not exact")
    return path


def _closed_origin_facts(path, file):
    # A clean stopped legacy database must have no residual SQLite sidecars.
    # Do not use immutable SQLite against a live or uncheckpointed origin.
    if any(os.path.lexists(str(path)+suffix) for suffix in ("-wal","-shm","-journal")):
        raise RuntimeError("legacy database is not closed")
    def facts(info):
        return (info.st_dev,info.st_ino,info.st_size,info.st_mtime_ns,info.st_ctime_ns,
                info.st_mode,info.st_uid,info.st_gid,info.st_nlink)
    info = os.fstat(file.fileno())
    if (not stat.S_ISREG(info.st_mode) or info.st_nlink != 1
            or info.st_uid != os.geteuid() or info.st_mode & 0o022
            or info.st_size <= 0 or info.st_size > 64*1024*1024
            or facts(path.lstat()) != facts(info)):
        raise RuntimeError("legacy closed database identity or supported extent refused")
    return facts(info)


def snapshot_frozen_legacy_source(plan, backup_directory, verify_exclusive):
    """Actual closed original to exclusive fsynced protected artifact.

    The real operator provides the current stopped-role/mount/fd observation
    before and after the effect. This routine never opens the origin writable,
    never checkpoints it and never assumes that a same-device copy is an
    independent backup. Both artifacts are preserved on uncertainty.
    """
    try:
        path = _frozen_source(plan)
        directory = _selected_rehearsal_path(backup_directory, plan.shared_mount)
        expected_directory = _private_directory(directory)
        if any(directory.iterdir()):
            raise RuntimeError("fresh protected frozen snapshot directory required")
        verify_exclusive()
        fd = os.open(path, os.O_RDONLY|os.O_NOFOLLOW|os.O_CLOEXEC)
        with os.fdopen(fd,"rb") as source:
            before = _closed_origin_facts(path,source)
            dir_fd = os.open(directory,os.O_RDONLY|os.O_DIRECTORY|os.O_NOFOLLOW|os.O_CLOEXEC)
            try:
                info = os.fstat(dir_fd)
                if (info.st_dev,info.st_ino) != expected_directory:
                    raise RuntimeError("snapshot destination changed")
                out_fd = os.open("frozen-legacy.sqlite3",os.O_WRONLY|os.O_CREAT|os.O_EXCL|os.O_NOFOLLOW|os.O_CLOEXEC,0o600,dir_fd=dir_fd)
                with os.fdopen(out_fd,"wb") as target:
                    os.fchmod(target.fileno(),0o600)
                    digest = hashlib.sha256()
                    count = 0
                    while chunk := source.read(1024*1024):
                        count += len(chunk)
                        if count > before[2]:
                            raise RuntimeError("legacy origin grew during snapshot")
                        digest.update(chunk)
                        target.write(chunk)
                    if count != before[2] or _closed_origin_facts(path,source) != before:
                        raise RuntimeError("legacy origin changed during snapshot")
                    target.flush()
                    os.fsync(target.fileno())
                os.fsync(dir_fd)
            finally:
                os.close(dir_fd)
            verify_exclusive()
            if _closed_origin_facts(path,source) != before or _private_directory(directory)!=expected_directory:
                raise RuntimeError("frozen source or destination changed after copy")
        backup = _inspect_artifact_shape(directory/"frozen-legacy.sqlite3")
        if (backup.file_identity == before[:2] or backup.size != count or backup.digest != digest.hexdigest()):
            raise RuntimeError("frozen snapshot readback mismatch")
        result = FrozenLegacySnapshot(before,backup,backup.file_identity[0]!=before[0])
        verify_frozen_legacy_source(plan,result,verify_exclusive)
        return result
    except (OSError, sqlite3.Error) as error:
        raise RuntimeError("closed legacy snapshot unavailable; preserve existing artifacts") from error


def verify_frozen_legacy_source(plan,snapshot,verify_exclusive):
    """Read back the exact original before any pre-candidate legacy restart."""
    try:
        path = _frozen_source(plan)
        verify_exclusive()
        fd = os.open(path,os.O_RDONLY|os.O_NOFOLLOW|os.O_CLOEXEC)
        with os.fdopen(fd,"rb") as source:
            before = _closed_origin_facts(path,source)
            if before != snapshot.source_facts:
                raise RuntimeError("frozen legacy origin changed")
            digest = hashlib.sha256()
            while chunk := source.read(1024*1024):
                digest.update(chunk)
            verify_exclusive()
            if (_closed_origin_facts(path,source)!=before or digest.hexdigest()!=snapshot.backup.digest):
                raise RuntimeError("frozen legacy origin readback mismatch")
        return True
    except (OSError, sqlite3.Error) as error:
        raise RuntimeError("frozen legacy origin unavailable; preserve both databases") from error
