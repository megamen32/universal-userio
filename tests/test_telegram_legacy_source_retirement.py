"""Ensure the obsolete Node host installer cannot be mistaken for current Telegram packaging."""
import json
import unittest
from pathlib import Path

ROOT=Path(__file__).resolve().parents[1]

class TelegramRetirement(unittest.TestCase):
    def test_old_node_host_unit_no_longer_distributed(self):
        self.assertFalse((ROOT/"deploy/userio-telegram-ingress.service").exists())

    def test_rust_container_and_supervisor_sources_remain(self):
        docker=(ROOT/"Dockerfile").read_text()
        self.assertIn("COPY --from=telegram-rust-build /build/target/release/userio-telegram-grammers /usr/local/bin/userio-telegram-grammers",docker)
        self.assertNotIn("COPY --chmod=u=rwX,go=rX deploy/telegram-qr-connector /opt/userio-telegram-qr",docker)
        self.assertNotIn("cd /opt/userio-telegram-qr && npm ci",docker)
        example=json.loads((ROOT/"deploy/containers/telegram-rust.process.example.json").read_text())
        self.assertEqual(example["command"],["/usr/local/bin/userio-telegram-grammers"])
        default=json.loads((ROOT/"deploy/containers/processes.example.json").read_text())
        self.assertFalse(any(p["name"]=="telegram" for p in default["processes"]))
        installer=(ROOT/"scripts/container_release.py").read_text()
        self.assertIn("'userio-telegram-ingress.service': ('telegram', ['/usr/local/bin/userio-telegram-grammers'])",installer)
        self.assertIn("legacy Telegram process configuration is not supported",installer)

    def test_historical_documentation_no_longer_links_deleted_unit(self):
        self.assertNotIn("../../deploy/userio-telegram-ingress.service",
                         (ROOT/"docs/operations/stt-ocr.md").read_text())

if __name__=="__main__":
    unittest.main()
