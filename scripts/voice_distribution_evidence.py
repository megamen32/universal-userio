#!/usr/bin/env python3
"""Check a receipt against independently supplied distribution evidence.

Receipt validation is deliberately separate from CLI/runtime qualification.
No downloading, installation, binary execution, or legal approval occurs here.
"""
import argparse
import hashlib
import json
import re
from pathlib import Path


SCOPE = "locked-debian-asterisk-cli"
HEX = re.compile(r"[0-9a-f]{64}")
SOURCE = re.compile(r"([a-z0-9][a-z0-9+.-]*)(?: \(([^ ()]+)\))?")
SAFE_NAME = re.compile(r"[A-Za-z0-9][A-Za-z0-9+._~-]*")
SAFE_LICENSE = re.compile(r"[A-Za-z0-9][A-Za-z0-9+._-]*")


def require(ok, message):
    if not ok:
        raise ValueError(message)


def exact_keys(obj, fields, label):
    require(isinstance(obj, dict) and set(obj) == set(fields.split()), f"invalid {label} fields")


def digest(value, label):
    require(isinstance(value, str) and HEX.fullmatch(value) is not None, f"invalid {label} SHA256")


def safe_name(value, label, pattern=SAFE_NAME):
    require(isinstance(value, str) and pattern.fullmatch(value) is not None, f"invalid {label} name")


def sized_file(value):
    exact_keys(value, "filename sha256 size", "source file")
    safe_name(value["filename"], "source file")
    digest(value["sha256"], "source file")
    require(type(value["size"]) is int and value["size"] > 0, "source file must have positive size")


def index_unique(rows, key, label):
    require(isinstance(rows, list) and rows, f"missing {label}")
    result = {}
    for value in rows:
        k = key(value)
        require(k not in result, f"duplicate {label}: {k}")
        result[k] = value
    return result


def source_key(row):
    exact_keys(row, "name version dsc files", "source package")
    safe_name(row["name"], "source package")
    version = row["version"]
    require(isinstance(version, str) and bool(re.fullmatch(r"[A-Za-z0-9.+:~_-]+", version)),
            "invalid source version")
    sized_file(row["dsc"])
    require(row["dsc"]["filename"].endswith(".dsc"), "missing .dsc")
    files = index_unique(row["files"], lambda f: (sized_file(f), f["filename"])[1], "source member")
    require(row["dsc"]["filename"] not in files and not any(n.endswith(".dsc") for n in files),
            "duplicate .dsc in source components")
    return row["name"], version


def source_inventory(rows):
    inventory = index_unique(rows, source_key, "source package")
    # Order-independent, but no duplicates or hidden extra members.
    return {key: dict(row, files=sorted(row["files"], key=lambda f: f["filename"]))
            for key, row in inventory.items()}


def binary_key(row):
    exact_keys(row, "package version architecture deb_sha256 source_name source_version notice licenses",
               "binary package")
    safe_name(row["package"], "binary package")
    digest(row["deb_sha256"], "binary package")
    notice = row["notice"]
    exact_keys(notice, "path sha256", "copyright notice")
    require(notice["path"] == f"notices/{row['package']}/copyright", "unexpected notice path")
    digest(notice["sha256"], "copyright notice")
    def license_key(entry):
        exact_keys(entry, "id path sha256", "license text")
        safe_name(entry["id"], "license ID", SAFE_LICENSE)
        require(entry["path"] == f"licenses/{entry['id']}.txt", "unexpected license text path")
        digest(entry["sha256"], "license text")
        return entry["id"]
    index_unique(row["licenses"], license_key, "license text")
    return row["package"]


def binary_inventory(rows):
    inventory = index_unique(rows, binary_key, "binary package")
    normalized = {key: dict(row, licenses=sorted(row["licenses"], key=lambda x: x["id"]))
                  for key, row in inventory.items()}
    text_hashes = {}
    for row in normalized.values():
        for text in row["licenses"]:
            old = text_hashes.setdefault(text["path"], text["sha256"])
            require(old == text["sha256"], "conflicting digest for shared license text")
    return normalized


def locked_packages(lock):
    require(lock.get("schema") == 1 and lock.get("architecture") == "amd64", "unsupported archive lock")
    def key(row):
        return row["Package"]
    packages = index_unique(lock.get("packages"), key, "locked binary package")
    result = {}
    for name, row in packages.items():
        match = SOURCE.fullmatch(row["Source"])
        require(match is not None, f"invalid locked source for {name}")
        require(row["Architecture"] in ("amd64", "all"), f"unexpected locked architecture for {name}")
        digest(row["SHA256"], f"locked {name}")
        result[name] = dict(package=name, version=row["Version"], architecture=row["Architecture"],
                            deb_sha256=row["SHA256"], source_name=match[1],
                            source_version=match[2] or row["Version"])
    require("asterisk" in result, "Asterisk package missing from lock")
    return result


def check_pinned_asterisk_source(lock, expected, binary):
    pinned = lock["asterisk_source"]
    key = binary["source_name"], binary["source_version"]
    row = expected[key]
    require(row["dsc"]["sha256"] == pinned["dsc_sha256"], "Asterisk .dsc differs from archive lock")
    files = sorted(pinned["files"], key=lambda f: f["filename"])
    require(row["files"] == files, "Asterisk source components differ from archive lock")


def validate(lock_bytes, receipt, *, expected_artifact_sha256, expected_sources, expected_packages):
    """Validate metadata; expected inputs must be derived independently from verified evidence.

    All 27 locked binary packages are required, not just eager loader dependencies.
    A valid receipt is not a signature, proof of possession, ABI test or clearance.
    """
    digest(expected_artifact_sha256, "expected image artifact")
    lock = json.loads(lock_bytes, object_pairs_hook=unique_json_pairs)
    locked = locked_packages(lock)
    exact_keys(receipt, "schema scope artifact_sha256 lock_sha256 sources packages", "receipt")
    require(type(receipt["schema"]) is int and receipt["schema"] == 1 and receipt["scope"] == SCOPE,
            "unsupported distribution evidence scope")
    require(receipt["artifact_sha256"] == expected_artifact_sha256, "wrong image artifact digest")
    require(receipt["lock_sha256"] == hashlib.sha256(lock_bytes).hexdigest(), "wrong archive lock digest")
    sources = source_inventory(receipt["sources"])
    trusted_sources = source_inventory(expected_sources)
    packages = binary_inventory(receipt["packages"])
    trusted_packages = binary_inventory(expected_packages)
    require(set(packages) == set(locked) == set(trusted_packages), "locked binary package coverage differs")
    required_sources = {(p["source_name"], p["source_version"]) for p in locked.values()}
    require(set(sources) == required_sources == set(trusted_sources), "locked source package coverage differs")
    for name, identity in locked.items():
        require(all(packages[name][k] == v for k, v in identity.items()),
                f"binary/source identity differs from lock: {name}")
    check_pinned_asterisk_source(lock, sources, locked["asterisk"])
    require(sources == trusted_sources, "source inventory differs from independently verified metadata")
    require(packages == trusted_packages, "notice/license or binary evidence differs from independently verified metadata")
    return {"scope": SCOPE, "artifact_sha256": expected_artifact_sha256,
            "lock_sha256": receipt["lock_sha256"], "binary_packages": len(packages),
            "source_packages": len(sources), "metadata_valid": True, "publication_authorized": False}


def unique_json_pairs(pairs):
    result = {}
    for key, value in pairs:
        require(key not in result, f"duplicate JSON key: {key}")
        result[key] = value
    return result


def load_json(path):
    return json.loads(path.read_bytes(), object_pairs_hook=unique_json_pairs)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--lock", required=True, type=Path)
    parser.add_argument("--receipt", required=True, type=Path)
    parser.add_argument("--expected-artifact-sha256", required=True)
    parser.add_argument("--expected-sources", required=True, type=Path)
    parser.add_argument("--expected-packages", required=True, type=Path)
    args = parser.parse_args()
    try:
        # The checked lock bytes are also the exact digest-bound input.
        lock_bytes = args.lock.read_bytes()
        json.loads(lock_bytes, object_pairs_hook=unique_json_pairs)
        result = validate(lock_bytes, load_json(args.receipt),
                          expected_artifact_sha256=args.expected_artifact_sha256,
                          expected_sources=load_json(args.expected_sources),
                          expected_packages=load_json(args.expected_packages))
    except (ValueError, KeyError, TypeError, OSError) as exc:
        parser.exit(1, f"distribution evidence rejected: {exc}\n")
    print(json.dumps(result, sort_keys=True))


if __name__ == "__main__":
    main()
