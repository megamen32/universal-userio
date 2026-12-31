"""Closed legacy SQLite artifact verification, restore and frozen snapshots.

No live writer authority is created by these effects.
"""
from contextlib import closing
from dataclasses import dataclass
import hashlib
import os
from pathlib import Path
import sqlite3
import stat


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
