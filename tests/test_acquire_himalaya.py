"""Inert archived bytes only; no package download or execution."""
import hashlib
import io
import tarfile
import unittest
from pathlib import Path
from tempfile import TemporaryDirectory
from unittest.mock import patch
import sys

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "scripts"))
import acquire_himalaya as acquisition


def elf(machine=62):
    return b"\x7fELF\x02\x01\x01" + b"\0" * 11 + machine.to_bytes(2, "little") + b"\0" * 48


def archive(*members):
    stream = io.BytesIO()
    with tarfile.open(fileobj=stream, mode="w:gz") as tar:
        for name, data in members:
            info = tarfile.TarInfo(name)
            info.size = len(data)
            tar.addfile(info, io.BytesIO(data))
    return stream.getvalue()


class HimalayaAcquisitionTests(unittest.TestCase):
    def test_pinned_amd64_release(self):
        self.assertEqual(acquisition.VERSION, "v2.0.0")
        self.assertEqual(acquisition.ARCHIVE_SHA256,
                         "2c4184b43787b789de121e17b255d479b8cb03fc91b49fecc5197a2b7772bcf3")

    def test_extract_only_unique_safe_amd64_binary(self):
        self.assertEqual(acquisition.extract_binary(archive(("bin/himalaya", elf()))), elf())
        for invalid in [
            archive(("himalaya", elf(183))),
            archive(("himalaya", elf()), ("bin/himalaya", elf())),
            archive(("../himalaya", elf())),
            archive(("README", b"not a binary")),
        ]:
            with self.subTest(invalid=invalid), self.assertRaises(ValueError):
                acquisition.extract_binary(invalid)

    def test_download_checks_size_and_digest(self):
        payload = b"synthetic archive"
        digest = hashlib.sha256(payload).hexdigest()
        with patch.object(acquisition, "urlopen", return_value=io.BytesIO(payload)):
            self.assertEqual(acquisition.download_verified("https://example.invalid/x", digest, len(payload)), payload)
        for expected, size in [("0" * 64, len(payload)), (digest, len(payload)-1)]:
            with patch.object(acquisition, "urlopen", return_value=io.BytesIO(payload)), self.assertRaises(ValueError):
                acquisition.download_verified("https://example.invalid/x", expected, size)

    def test_writes_binary_and_licenses_only_after_all_inputs_verified(self):
        binary = elf()
        inputs = [archive(("himalaya", binary)), b"Apache fixture", b"MIT fixture"]
        with TemporaryDirectory() as tmp:
            output = Path(tmp)
            with patch.object(acquisition, "download_verified", side_effect=inputs):
                acquisition.acquire(output)
            self.assertEqual((output / "himalaya").read_bytes(), binary)
            self.assertEqual((output / "himalaya").stat().st_mode & 0o777, 0o755)
            self.assertEqual((output / "himalaya-licenses" / "LICENSE-MIT").read_bytes(), b"MIT fixture")
            self.assertEqual((output / "himalaya-licenses" / "LICENSE-APACHE").read_bytes(), b"Apache fixture")
        with TemporaryDirectory() as tmp:
            output = Path(tmp)
            with patch.object(acquisition, "download_verified", side_effect=[inputs[0], inputs[1], ValueError("bad license")]), self.assertRaises(ValueError):
                acquisition.acquire(output)
            self.assertEqual(list(output.iterdir()), [])


if __name__ == "__main__":
    unittest.main()
