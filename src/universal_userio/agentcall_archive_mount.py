"""Fail-closed Linux mount verification for the opt-in archive receiver.

Mountinfo proves the current filesystem boundary, not the storage system's
persistence policy. The operator must explicitly name the approved persistent
mount, provision it, and keep the deployment's single-writer invariant.
"""
from dataclasses import dataclass
import os
from pathlib import Path
import re

MAX_MOUNTINFO = 2 * 1024 * 1024
# Expected persistent Linux/K3s filesystem families. An unknown filesystem is
# not assumed durable; overlay, tmpfs, ramfs and rootfs are deliberately absent.
PERSISTENT_FILESYSTEMS = frozenset({'ext4', 'xfs', 'btrfs', 'zfs', 'nfs', 'nfs4', 'ceph'})
ESCAPES = {'040': ' ', '011': '\t', '012': '\n', '134': '\\'}


@dataclass(frozen=True)
class Mount:
    mount_id: int
    parent_id: int
    major: int
    minor: int
    mount_root: str
    mountpoint: str
    options: frozenset
    fstype: str
    source: str
    superoptions: frozenset


def unescape(value):
    if re.search(r'\\(?!040|011|012|134)', value):
        raise ValueError('invalid mountinfo escape')
    return re.sub(r'\\(040|011|012|134)', lambda m: ESCAPES[m[1]], value)


def parse_mountinfo(text):
    """Parse kernel mountinfo fields; preserve identity and exact decoded paths."""
    if not isinstance(text, str) or not text or len(text) > MAX_MOUNTINFO:
        raise ValueError('invalid mountinfo size')
    mounts = []
    for line in text.splitlines():
        before, separator, after = line.partition(' - ')
        fields, tail = before.split(), after.split()
        if not separator or len(fields) < 6 or len(tail) != 3:
            raise ValueError('invalid mountinfo record')
        mount_id, parent_id = int(fields[0]), int(fields[1])
        device = fields[2].split(':')
        if len(device) != 2 or not all(v.isascii() and v.isdecimal() for v in device):
            raise ValueError('invalid mountinfo device')
        major, minor = map(int, device)
        root, mountpoint = unescape(fields[3]), unescape(fields[4])
        if (mount_id <= 0 or parent_id < 0 or not root.startswith('/')
                or not mountpoint.startswith('/') or str(Path(mountpoint)) != mountpoint
                or '..' in Path(mountpoint).parts):
            raise ValueError('invalid mountinfo mountpoint')
        mounts.append(Mount(mount_id, parent_id, major, minor, root, mountpoint,
                            frozenset(fields[5].split(',')), tail[0], unescape(tail[1]),
                            frozenset(tail[2].split(','))))
    if not mounts or len({m.mount_id for m in mounts}) != len(mounts):
        raise ValueError('invalid mountinfo identities')
    return mounts


def read_mountinfo():
    # Fixed process-local kernel metadata, never a caller-selected file.
    with open('/proc/self/mountinfo', 'rb') as stream:
        data = stream.read(MAX_MOUNTINFO + 1)
    if len(data) > MAX_MOUNTINFO:
        raise OSError('archive mount metadata unavailable')
    return os.fsdecode(data)


def _read_write(options):
    return 'rw' in options and 'ro' not in options


def select_mount(root, configured, mounts):
    """Pure policy: exact approved boundary, with no intervening/nested mount."""
    root = Path(root)
    if (not isinstance(configured, str) or not configured or not root.is_absolute()
            or '..' in root.parts):
        raise ValueError('explicit archive mount required')
    approved = Path(configured)
    if (not approved.is_absolute() or approved == Path('/') or str(approved) != configured
            or '..' in approved.parts or not root.is_relative_to(approved)):
        raise ValueError('explicit archive mount must contain canonical root')
    exact = [m for m in mounts if m.mountpoint == configured]
    if len(exact) != 1:
        raise ValueError('unique archive mount required')
    selected = exact[0]
    if (selected.fstype not in PERSISTENT_FILESYSTEMS or not _read_write(selected.options)
            or not _read_write(selected.superoptions)):
        raise ValueError('approved writable persistent filesystem required')
    for m in mounts:
        p = Path(m.mountpoint)
        if p != approved and p.is_relative_to(approved) and (root.is_relative_to(p) or p.is_relative_to(root)):
            raise ValueError('unexpected archive overmount')
    return selected


def verified_mount(root, configured, text):
    """Match the explicit kernel mount and actual canonical directory device."""
    try:
        root = Path(root)
        mount = select_mount(root, configured, parse_mountinfo(text))
        approved = Path(configured)
        if (root.resolve(strict=True) != root or approved.resolve(strict=True) != approved
                or not root.is_dir() or not approved.is_dir()):
            raise ValueError('archive root or mount not canonical')
        for path in (root, approved):
            dev = path.stat().st_dev
            if (os.major(dev), os.minor(dev)) != (mount.major, mount.minor):
                raise ValueError('archive mount device mismatch')
        return mount
    except (OSError, ValueError, TypeError, OverflowError, RuntimeError):
        # Never disclose kernel paths, filesystem sources or configuration.
        raise OSError('archive mount verification failed') from None
