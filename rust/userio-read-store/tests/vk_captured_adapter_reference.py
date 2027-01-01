import asyncio
import importlib.util
import sys
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[3]
sys.path.insert(0, str(ROOT / "src"))
from userio_adapter_sdk import stable_ref_id

spec = importlib.util.spec_from_file_location(
    "vk_captured_reference", ROOT / "src/universal_userio/channels/vk.py"
)
legacy = importlib.util.module_from_spec(spec)
spec.loader.exec_module(legacy)

ROWS = [
    {"message_id": "vk-1", "sender": "p", "sender_name": "First", "body": "",
     "text": "fallback", "date": 123, "out": 1,
     "attachments": [{"content_type": "image/webp", "filename": "a.webp"},
                     {"content_type": "ignored", "filename": "ignored"}]},
    {"id": 27, "from": "p", "sender_name": "Second", "text": "second"},
    {"message_id": "vk-other", "sender": 777, "body": "other"},
    {"message_id": "vk-empty", "body": "empty sender"},
]


class CapturedVKReference(unittest.TestCase):
    def test_existing_adapter_chats_order_and_first_title(self):
        channel = legacy.VkChannel(lambda: ROWS)
        self.assertEqual([(c.id, c.title, c.kind, c.unread_count)
                          for c in asyncio.run(channel.list_chats())],
                         [("p", "First", "dm", 0), ("777", "777", "dm", 0)])

    def test_existing_adapter_message_and_first_attachment(self):
        channel = legacy.VkChannel(lambda: ROWS)
        m = asyncio.run(channel.read_message("p", stable_ref_id("vk-1")))
        self.assertEqual((m.chat_id, m.id, m.sender_id, m.text, m.date,
                          m.media_type, m.filename, m.out),
                         ("p", stable_ref_id("vk-1"), "p", "fallback", 123,
                          "image/webp", "a.webp", True))
        self.assertIsNone(asyncio.run(channel.read_message("777", m.id)))
        self.assertEqual(asyncio.run(channel.read_chat("p", 0))[1].id, stable_ref_id("27"))

    def test_existing_adapter_slice_semantics(self):
        channel = legacy.VkChannel(lambda: ROWS)
        for limit, count in [(None, 2), (0, 2), (-1, 1), (-3, 0), (1, 1)]:
            self.assertEqual(len(asyncio.run(channel.read_chat("p", limit))), count)

    def test_native_candidate_present(self):
        rust = ROOT / "rust/userio-read-store/src"
        self.assertTrue((rust / "vk_captured_projection.rs").is_file(), "native VK selection absent")
        self.assertTrue((rust / "vk_captured_adapter.rs").is_file(), "native VK adapter absent")


if __name__ == "__main__":
    unittest.main()
