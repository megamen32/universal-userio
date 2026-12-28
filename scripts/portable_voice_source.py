"""Validate and emit the exact tracked source archive for a no-publish core build.

This is not a registry, deployment, dependency, or secret-scanning operation.
It only accepts a complete clean checkout at an explicitly pinned commit.
"""

import argparse
import io
import os
from pathlib import Path
import re
import subprocess
import sys
import tarfile


REQUIRED = {b"Dockerfile", b".dockerignore"}
GIT = ["git", "-c", "core.attributesFile=/dev/null", "-c", "core.fsmonitor=false",
       "-c", "tar.umask=0022"]
ENV = {**os.environ, "GIT_NO_REPLACE_OBJECTS": "1", "GIT_ATTR_NOSYSTEM": "1"}


class SourceError(Exception):
    pass


def git(*args):
    try:
        return subprocess.check_output([*GIT, *args], env=ENV, stderr=subprocess.DEVNULL)
    except (OSError, subprocess.CalledProcessError) as exc:
        raise SourceError("Git source validation failed") from exc


def verify_required_archive_files(sha):
    tree = {}
    for entry in git("ls-tree", "-r", "-z", sha).split(b"\0"):
        if not entry:
            continue
        metadata, name = entry.split(b"\t", 1)
        if (name.startswith(b"deploy/containers/external/")
                or name in {b"deploy/containers/release.json", b"deploy/containers/portable-release.json"}
                or name.rsplit(b"/", 1)[-1] == b"userio_hermes_dispatcher.py"):
            raise SourceError("generated/private input in tracked source")
        mode = metadata.split(b" ", 1)[0]
        if mode == b"160000":
            raise SourceError("Git submodules are not included in the tracked archive")
        tree[name] = mode
    if any(tree.get(name) not in {b"100644", b"100755"} for name in REQUIRED):
        raise SourceError("missing or non-regular required archive file")
    # Check the real archive selection, not merely the tree. export-ignore can
    # remove a required file even when both files are in the pinned commit.
    try:
        selected = git("archive", "--format=tar", sha, "--", "Dockerfile", ".dockerignore")
        with tarfile.open(fileobj=io.BytesIO(selected)) as archive:
            found = {os.fsencode(item.name) for item in archive if item.isfile()}
    except (SourceError, tarfile.TarError) as exc:
        raise SourceError("cannot verify required archive files") from exc
    if not REQUIRED.issubset(found):
        raise SourceError("missing required archive file")


def validate_checkout(sha):
    if not re.fullmatch(r"[0-9a-f]{40}", sha):
        raise SourceError("source SHA must be a full commit SHA (lowercase hexadecimal)")
    root = Path(os.fsdecode(git("rev-parse", "--show-toplevel").rstrip(b"\n"))).resolve()
    if root != Path.cwd().resolve():
        raise SourceError("run from the repository root")
    if git("rev-parse", "HEAD").strip() != sha.encode("ascii"):
        raise SourceError("HEAD does not match the requested source SHA")
    if git("cat-file", "-t", sha).strip() != b"commit":
        raise SourceError("requested source is not a commit")
    # A sparse or assume-unchanged index can conceal local modifications from
    # status; neither is a complete fresh CI source checkout.
    entries = git("ls-files", "-v", "-z").split(b"\0")
    if any(entry and (entry[:1] == b"S" or entry[:1].islower()) for entry in entries):
        raise SourceError("checkout contains hidden index entries")
    if git("status", "--porcelain=v1", "-z", "--untracked-files=all", "--ignore-submodules=none"):
        raise SourceError("checkout is not clean")
    local_attrs = Path(os.fsdecode(git("rev-parse", "--git-path", "info/attributes").rstrip(b"\n")))
    if local_attrs.exists() and local_attrs.stat().st_size:
        raise SourceError("checkout contains local archive attributes")
    verify_required_archive_files(sha)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--sha", required=True)
    args = parser.parse_args()
    try:
        validate_checkout(args.sha)
        # Stream the immutable commit, not the working directory. Callers must
        # check the exit code before consuming the tar or starting Buildx.
        subprocess.run([*GIT, "archive", "--format=tar", args.sha], env=ENV,
                       stdout=sys.stdout.buffer, stderr=subprocess.DEVNULL, check=True)
    except (SourceError, OSError, subprocess.CalledProcessError) as exc:
        print(f"source preflight refused: {exc if isinstance(exc, SourceError) else 'Git archive failed'}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
