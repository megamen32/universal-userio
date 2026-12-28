"""Acquire the already deployed Himalaya version from pinned public upstream.

Version: UserIO deploy/first-contact-delivery.md specifies v2.0.0.
Archive SHA256 and size: https://api.github.com/repos/pimalaya/himalaya/releases/tags/v2.0.0
The verified upstream tag points to b1f6dece32c3afc97d44adeb148bf87e89fde140.
Cargo.toml at that commit declares MIT OR Apache-2.0. Preserve both notices
when copying the binary into a redistributed image. No host-installed binary,
mutable version resolution, package-manager state, or execution is required.
"""
import argparse
import hashlib
import io
from pathlib import Path, PurePosixPath
import tarfile
from urllib.request import urlopen

VERSION = "v2.0.0"
SOURCE_COMMIT = "b1f6dece32c3afc97d44adeb148bf87e89fde140"
ARCHIVE_NAME = "himalaya.x86_64-linux.tgz"
ARCHIVE_SHA256 = "2c4184b43787b789de121e17b255d479b8cb03fc91b49fecc5197a2b7772bcf3"
ARCHIVE_SIZE = 5000642
RELEASE_URL = f"https://github.com/pimalaya/himalaya/releases/download/{VERSION}/{ARCHIVE_NAME}"
LICENSE_BASE = f"https://raw.githubusercontent.com/pimalaya/himalaya/{SOURCE_COMMIT}"
LICENSES = {
    "LICENSE-APACHE": "9998ecba2c76365fb29ae8ff233b16927b1fb88fad7d1f1a8e7d0e93ae791769",
    "LICENSE-MIT": "94bc721fc860b328c7e46cd6fbd8abe272de507af391c40ce51e68ddb0fd098e",
}


def download_verified(url: str, digest: str, size: int | None = None) -> bytes:
    """Read at most the exact pinned archive size or 32 KiB for license text."""
    limit = size if size is not None else 32768
    with urlopen(url, timeout=90) as response:
        payload = response.read(limit + 1)
    if len(payload) > limit or (size is not None and len(payload) != size):
        raise ValueError("Unexpected Himalaya input size")
    if hashlib.sha256(payload).hexdigest() != digest:
        raise ValueError("Himalaya input SHA256 mismatch")
    return payload


def extract_binary(payload: bytes) -> bytes:
    """Extract only one regular ELF64 x86-64 executable, never archive paths."""
    with tarfile.open(fileobj=io.BytesIO(payload), mode="r:gz") as archive:
        candidates = [member for member in archive if PurePosixPath(member.name).name == "himalaya"]
        if len(candidates) != 1:
            raise ValueError("Expected exactly one Himalaya archive member")
        member = candidates[0]
        path = PurePosixPath(member.name)
        if path.is_absolute() or ".." in path.parts or not member.isfile():
            raise ValueError("Invalid Himalaya archive member")
        if not 20 <= member.size <= 128 * 1024 * 1024:
            raise ValueError("Invalid Himalaya executable size")
        stream = archive.extractfile(member)
        if stream is None:
            raise ValueError("Missing Himalaya executable")
        binary = stream.read()
    if (len(binary) != member.size or not binary.startswith(b"\x7fELF\x02\x01")
            or binary[18:20] != b"\x3e\x00"):
        raise ValueError("Himalaya is not an ELF64 x86-64 little-endian executable")
    return binary


def context_inputs():
    prefix = "deploy/containers/external/"
    binary = extract_binary(download_verified(RELEASE_URL, ARCHIVE_SHA256, ARCHIVE_SIZE))
    licenses = {
        prefix + "himalaya-licenses/" + name: download_verified(f"{LICENSE_BASE}/{name}", digest)
        for name, digest in LICENSES.items()
    }
    return {prefix + "himalaya": binary, **licenses}


def acquire(output_dir: Path) -> None:
    prefix = "deploy/containers/external/"
    inputs = context_inputs()
    output_dir.mkdir(parents=True, exist_ok=True)
    for name, payload in inputs.items():
        path = output_dir / name.removeprefix(prefix)
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_bytes(payload)
        if path.name == "himalaya":
            path.chmod(0o755)


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--output-dir", required=True, type=Path)
    args = parser.parse_args()
    acquire(args.output_dir)


if __name__ == "__main__":
    main()
