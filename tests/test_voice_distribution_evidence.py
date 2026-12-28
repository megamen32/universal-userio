import copy
import hashlib
import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "scripts"))
import voice_distribution_evidence as v


class DistributionEvidence(unittest.TestCase):
    def setUp(self):
        self.lock_bytes = (ROOT / "deploy/containers/asterisk-debian-amd64.lock.json").read_bytes()
        self.lock = json.loads(self.lock_bytes)
        self.artifact = "a" * 64
        identities = v.locked_packages(self.lock)
        self.packages = []
        sources = {}
        for name, identity in identities.items():
            src = identity["source_name"], identity["source_version"]
            self.packages.append(dict(identity, notice={"path": f"notices/{name}/copyright", "sha256": "b" * 64},
                                      licenses=[{"id": "Fixture-License", "path": "licenses/Fixture-License.txt",
                                                 "sha256": "c" * 64}]))
            if src not in sources:
                stem = f"{src[0]}_{src[1].split(':')[-1]}"
                sources[src] = dict(name=src[0], version=src[1],
                                    dsc={"filename": stem + ".dsc", "sha256": "d" * 64, "size": 1},
                                    files=[{"filename": stem + ".tar.xz", "sha256": "e" * 64, "size": 1}])
        ast = identities["asterisk"]
        pin = self.lock["asterisk_source"]
        row = sources[ast["source_name"], ast["source_version"]]
        row["dsc"]["sha256"] = pin["dsc_sha256"]
        row["files"] = copy.deepcopy(pin["files"])
        self.sources = list(sources.values())
        self.receipt = {"schema": 1, "scope": v.SCOPE, "artifact_sha256": self.artifact,
                        "lock_sha256": hashlib.sha256(self.lock_bytes).hexdigest(),
                        "sources": copy.deepcopy(self.sources), "packages": copy.deepcopy(self.packages)}

    def validate(self, receipt=None, **kw):
        return v.validate(self.lock_bytes, self.receipt if receipt is None else receipt,
                          expected_artifact_sha256=kw.get("artifact", self.artifact),
                          expected_sources=kw.get("sources", self.sources),
                          expected_packages=kw.get("packages", self.packages))

    def reject(self, mutate, **kw):
        receipt = copy.deepcopy(self.receipt)
        mutate(receipt)
        with self.assertRaises((ValueError, KeyError, TypeError)):
            self.validate(receipt, **kw)

    def test_exact_lock_coverage_and_never_clearance(self):
        result = self.validate()
        self.assertEqual((result["binary_packages"], result["source_packages"]), (27, 25))
        self.assertTrue(result["metadata_valid"])
        self.assertFalse(result["publication_authorized"])

    def test_identity_and_coverage(self):
        for f in [
            lambda r: r.update(artifact_sha256="0" * 64),
            lambda r: r.update(lock_sha256="0" * 64),
            lambda r: r.update(scope="entire-image"),
            lambda r: r.update(publication_authorized=True),
            lambda r: r["packages"].pop(),
            lambda r: r["packages"].append(r["packages"][0]),
            lambda r: r["packages"][0].update(version="wrong"),
            lambda r: r["packages"][0].update(source_version="wrong"),
            lambda r: r["packages"][0].update(deb_sha256="0" * 64),
            lambda r: r["sources"].pop(),
            lambda r: r["sources"].append(r["sources"][0]),
        ]:
            with self.subTest(f=f):
                self.reject(f)

    def test_missing_notice_and_license_text(self):
        for f in [
            lambda r: r["packages"][0].pop("notice"),
            lambda r: r["packages"][0]["notice"].update(sha256="wrong"),
            lambda r: r["packages"][0]["notice"].update(sha256="0" * 64),
            lambda r: r["packages"][0]["notice"].update(path="../copyright"),
            lambda r: r["packages"][0].update(licenses=[]),
            lambda r: r["packages"][0]["licenses"][0].update(sha256="0" * 64),
            lambda r: r["packages"][0]["licenses"][0].update(path="../license.txt"),
            lambda r: r["packages"][0]["licenses"].append(r["packages"][0]["licenses"][0]),
        ]:
            with self.subTest(f=f):
                self.reject(f)

    def test_source_inventory_and_pinned_asterisk(self):
        non_ast = next(i for i, x in enumerate(self.sources) if x["name"] != "asterisk")
        ast = next(i for i, x in enumerate(self.sources) if x["name"] == "asterisk")
        self.reject(lambda r: r["sources"][non_ast]["files"][0].update(sha256="0" * 64))
        self.reject(lambda r: r["sources"][non_ast]["files"][0].update(filename="../source.tar.xz"))
        self.reject(lambda r: r["sources"][non_ast]["files"][0].update(size=0))
        self.reject(lambda r: r["sources"][non_ast]["files"].append(r["sources"][non_ast]["files"][0]))
        self.reject(lambda r: r["sources"][non_ast].pop("dsc"))
        # Even matching a forged expected inventory cannot override the Asterisk lock.
        for field in ("dsc", "files"):
            bad = copy.deepcopy(self.receipt)
            if field == "dsc":
                bad["sources"][ast]["dsc"]["sha256"] = "0" * 64
            else:
                bad["sources"][ast]["files"].pop()
            with self.assertRaises(ValueError):
                self.validate(bad, sources=bad["sources"])

    def test_independent_inputs_required_and_order_irrelevant(self):
        bad = copy.deepcopy(self.packages)
        bad.pop()
        with self.assertRaises(ValueError):
            self.validate(packages=bad)
        receipt = copy.deepcopy(self.receipt)
        receipt["sources"].reverse()
        receipt["packages"].reverse()
        for row in receipt["sources"]:
            row["files"].reverse()
        self.assertTrue(self.validate(receipt)["metadata_valid"])

    def test_cli_is_metadata_only_and_rejects_bad_receipt(self):
        with tempfile.TemporaryDirectory() as path:
            p = Path(path)
            for name, data in [("receipt", self.receipt), ("sources", self.sources), ("packages", self.packages)]:
                (p / name).write_text(json.dumps(data))
            command = [sys.executable, "-B", str(ROOT / "scripts/voice_distribution_evidence.py"),
                       "--lock", str(ROOT / "deploy/containers/asterisk-debian-amd64.lock.json"),
                       "--receipt", str(p / "receipt"), "--expected-artifact-sha256", self.artifact,
                       "--expected-sources", str(p / "sources"), "--expected-packages", str(p / "packages")]
            result = subprocess.run(command, capture_output=True, text=True, check=True)
            self.assertFalse(json.loads(result.stdout)["publication_authorized"])
            (p / "receipt").write_text('{"schema":1,"schema":1}')
            result = subprocess.run(command, capture_output=True, text=True)
            self.assertNotEqual(result.returncode, 0)
            self.assertIn("duplicate JSON key", result.stderr)


if __name__ == "__main__":
    unittest.main()
