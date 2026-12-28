"""Deterministic portable release metadata from synthetic explicit artifacts."""
import hashlib
import io
import importlib.util
import tarfile
import tempfile
import json
import sys
import types
from unittest.mock import patch
from pathlib import Path
import unittest


MODULE = Path(__file__).resolve().parents[1] / "scripts" / "portable_voice_manifest.py"
REV = "a" * 40
ADAPTER_REV = "b" * 40
EXT = "deploy/containers/external/"
SRC = {
    "src/universal_userio/voice/agentcall_realtime_bridge.py": b"engine fixture",
    "src/universal_userio/voice/stt_provider.py": b"speech fixture",
    "deploy/containers/requirements.txt": b"dep==1",
    "deploy/containers/requirements-portable-voice.txt": b"dep==1",
}
ADAPTER = b"inert adapter fixture"
LOCK = "deploy/containers/asterisk-debian-amd64.lock.json"
LOCK_FIXTURE = {"schema": 1, "architecture": "amd64", "asterisk_version": "1:fixture",
                "expected_cli_version": "Asterisk fixture",
                "asterisk_source": {"fixture": "source"}}
SRC[LOCK] = json.dumps(LOCK_FIXTURE, sort_keys=True).encode()
ASTERISK = {EXT + "asterisk": b"binary fixture", EXT + "asterisk-libs/libfixture.so.1": b"library fixture",
            EXT + "asterisk-libs/libc.so.6": b"libc fixture",
            EXT + "asterisk-libs/ld-linux-x86-64.so.2": b"loader fixture"}


def digest(blob):
    return hashlib.sha256(blob).hexdigest()


def load():
    spec = importlib.util.spec_from_file_location("portable_voice_manifest", MODULE)
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


class PortableVoiceManifest(unittest.TestCase):
    def generate(self, **overrides):
        arguments = dict(revision=REV, tracked_files=SRC, adapter_revision=ADAPTER_REV,
                         adapter_sha256=digest(ADAPTER), adapter_payload=ADAPTER,
                         asterisk_files=ASTERISK,
                         expected_asterisk={name: digest(data) for name, data in ASTERISK.items()})
        arguments.update(overrides)
        return load().build_manifest(**arguments)

    def test_exact_existing_schema_and_canonical_bytes(self):
        first = self.generate()
        second = self.generate(tracked_files=dict(reversed(list(SRC.items()))),
                               asterisk_files=dict(reversed(list(ASTERISK.items()))))
        self.assertEqual(first, second)
        import json
        value = json.loads(first)
        self.assertEqual(value["revision"], REV)
        self.assertEqual(value["adapter_revision"], ADAPTER_REV)
        self.assertEqual(value["adapter_sha256"], digest(ADAPTER))
        self.assertEqual(value["modules"], {k: digest(v) for k, v in SRC.items() if "/voice/" in k})
        self.assertEqual(value["dependency_inputs"], {k: digest(v) for k, v in SRC.items() if "requirements" in k})
        self.assertEqual(value["asterisk_client"], {k: digest(v) for k, v in ASTERISK.items()})
        self.assertEqual(value["external_services"], ["Secretary SDK", "STT", "TTS", "UserIO API/MCP"])

    def test_rejects_private_adapter_mismatch_and_absent_dependency(self):
        for change in (
            {"adapter_payload": b"wrong"},
            {"adapter_sha256": "unknown"},
            {"tracked_files": {k:v for k,v in SRC.items() if "requirements-portable" not in k}},
            {"revision": "main"},
        ):
            with self.subTest(change=change), self.assertRaises(ValueError):
                self.generate(**change)

    def test_rejects_unknown_or_mismatched_asterisk_material(self):
        for change in (
            {"asterisk_files": dict(ASTERISK, **{EXT+"asterisk": b"changed"})},
            {"expected_asterisk": {EXT+"asterisk": digest(ASTERISK[EXT+"asterisk"])}},
            {"asterisk_files": {**ASTERISK, EXT+"asterisk-libs/../secret": b'x'},
             "expected_asterisk": {**{k:digest(v) for k,v in ASTERISK.items()}, EXT+"asterisk-libs/../secret": digest(b'x')}},
            {"asterisk_files": {}},
        ):
            with self.subTest(change=change), self.assertRaises(ValueError):
                self.generate(**change)

    def test_generated_inputs_may_not_be_smuggled_in_tracked_source(self):
        with self.assertRaises(ValueError):
            self.generate(tracked_files={**SRC, EXT+"agentcall_secretary_voice.py": ADAPTER})


    def test_archive_requires_exact_revision_and_regular_unique_inputs(self):
        def archive(items, revision=REV):
            data = io.BytesIO()
            with tarfile.open(fileobj=data, mode="w", format=tarfile.PAX_FORMAT,
                              pax_headers={"comment": revision}) as output:
                for name, body in items:
                    member = tarfile.TarInfo(name)
                    member.size = len(body)
                    output.addfile(member, io.BytesIO(body))
            data.seek(0)
            return data
        module = load()
        self.assertEqual(module.tracked_inputs(archive(SRC.items()), REV), SRC)
        for data in (
            archive(SRC.items(), "c" * 40),
            archive([*SRC.items(), next(iter(SRC.items()))]),
            archive([*SRC.items(), (EXT+"agentcall_secretary_voice.py", ADAPTER)]),
        ):
            with self.assertRaises(ValueError):
                module.tracked_inputs(data, REV)

    def test_receipt_must_bind_exact_tracked_debian_lock_and_verified_cli(self):
        module = load()
        expected = {name: digest(payload) for name, payload in ASTERISK.items()}
        receipt = self.asterisk_receipt()
        self.assertEqual(module.checked_asterisk_receipt(receipt, SRC), expected)
        for override in (
            {"schema": 2}, {"lock_sha256": "0"*64}, {"architecture": "arm64"},
            {"asterisk_version": "1:other"}, {"cli_version": "different"},
            {"source": {}}, {"loader_resolution": ["libc.so.6"]},
            {"loader_resolution": receipt["loader_resolution"] + ["absent.so"]},
            {"files": {EXT+"asterisk": digest(ASTERISK[EXT+"asterisk"])}},
        ):
            with self.subTest(override=override), self.assertRaises(ValueError):
                module.checked_asterisk_receipt(dict(receipt, **override), SRC)
        with self.assertRaises(ValueError):
            module.checked_asterisk_receipt({"files": expected}, SRC)
        with self.assertRaises(ValueError):
            module.checked_asterisk_receipt(receipt, {k:v for k,v in SRC.items() if k != LOCK})

    def asterisk_receipt(self):
        return {"schema": 1, "lock_sha256": digest(SRC[LOCK]), "architecture": "amd64",
                "asterisk_version": LOCK_FIXTURE["asterisk_version"],
                "cli_version": LOCK_FIXTURE["expected_cli_version"],
                "source": LOCK_FIXTURE["asterisk_source"],
                "loader_resolution": ["ld-linux-x86-64.so.2", "libc.so.6", "libfixture.so.1"],
                "files": {k:digest(v) for k,v in ASTERISK.items()}}

    def test_explicit_cli_writes_only_verified_manifest_and_never_overwrites(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            archive = root / "source.tar"
            with tarfile.open(archive, mode="w", format=tarfile.PAX_FORMAT,
                              pax_headers={"comment": REV}) as output:
                for name, body in SRC.items():
                    member = tarfile.TarInfo(name); member.size = len(body)
                    output.addfile(member, io.BytesIO(body))
            private = root / "adapter.py"; private.write_bytes(ADAPTER)
            artifacts = root / "external"; artifacts.mkdir()
            for name, data in ASTERISK.items():
                path = artifacts / name.removeprefix(EXT)
                path.parent.mkdir(parents=True, exist_ok=True)
                path.write_bytes(data)
            receipt = root / "receipt.json"
            receipt.write_text(json.dumps(self.asterisk_receipt()))
            result = root / "portable-release.json"
            module = load()
            argv = ["portable_voice_manifest.py", "--revision", REV,
                    "--source-archive", str(archive), "--adapter", str(private),
                    "--asterisk-receipt", str(receipt), "--artifact-root", str(artifacts),
                    "--output", str(result)]
            pin = types.SimpleNamespace(ADAPTER_REVISION=ADAPTER_REV, ADAPTER_SHA=digest(ADAPTER))
            with patch.dict(sys.modules, {"voice_container": pin}), patch.object(sys, "argv", argv):
                private.write_bytes(b"changed")
                with self.assertRaises(ValueError):
                    module.main()
                self.assertFalse(result.exists())
                private.write_bytes(ADAPTER)
                receipt.write_text(json.dumps({"files": self.asterisk_receipt()["files"]}))
                with self.assertRaises(ValueError):
                    module.main()
                self.assertFalse(result.exists())
                receipt.write_text(json.dumps(self.asterisk_receipt()))
                module.main()
                original = result.read_bytes()
                self.assertEqual(original, self.generate())
                self.assertEqual(result.stat().st_mode & 0o777, 0o600)
                with self.assertRaises(FileExistsError):
                    module.main()
                self.assertEqual(result.read_bytes(), original)


    def test_private_context_contains_only_tracked_allowlist_and_verified_additions(self):
        module = load()
        def source():
            result = io.BytesIO()
            with tarfile.open(fileobj=result, mode="w", format=tarfile.PAX_FORMAT,
                              pax_headers={"comment": REV}) as tar:
                for name, body in {**SRC, "Dockerfile": b"source", "pyproject.toml": b"project",
                                   "scripts/voice_container.py": b"tool", "unrelated.txt": b"excluded"}.items():
                    member = tarfile.TarInfo(name); member.size = len(body)
                    tar.addfile(member, io.BytesIO(body))
            result.seek(0)
            return result
        first, second = io.BytesIO(), io.BytesIO()
        for output in (first, second):
            module.assemble_context(
                source(), output, revision=REV, manifest=self.generate(),
                adapter_payload=ADAPTER, asterisk_files=ASTERISK,
            )
        self.assertEqual(first.getvalue(), second.getvalue())
        first.seek(0)
        with tarfile.open(fileobj=first) as tar:
            self.assertNotIn("unrelated.txt", tar.getnames())
            self.assertEqual(tar.extractfile(EXT+"agentcall_secretary_voice.py").read(), ADAPTER)
            self.assertEqual(tar.extractfile("deploy/containers/portable-release.json").read(), self.generate())
            for name, data in ASTERISK.items():
                self.assertEqual(tar.extractfile(name).read(), data)
        with self.assertRaises(ValueError):
            module.assemble_context(source(), io.BytesIO(), revision=REV, manifest=self.generate(),
                                    adapter_payload=b"wrong", asterisk_files=ASTERISK)
