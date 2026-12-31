"""Source-level EmailChannel runtime binding fixtures, no real provider.

A correlated synthetic evaluator witnesses the exact existing local command
call. Compiled operation parity is covered by the Rust command tests; this
script does not assert that a Rust binary was executed.
"""
import asyncio
from datetime import datetime, timezone
import importlib.util
import json
import os
from pathlib import Path
import sys

ROOT = Path(__file__).resolve().parents[4]
sys.path.insert(0, str(ROOT / "src"))
from universal_userio import rust_core_binding as binding

spec = importlib.util.spec_from_file_location(
    "fixture_email_module", ROOT / "src/universal_userio/channels/email.py"
)
mail = importlib.util.module_from_spec(spec)
sys.modules[spec.name] = mail
spec.loader.exec_module(mail)
DATE = datetime(2026, 1, 1, 12, 30, tzinfo=timezone.utc)
ROW = dict(uid=7, sender="fictional@example.invalid", body="sample",
           message_id=" <fixture@example.invalid> ", in_reply_to="<parent@example.invalid>",
           date=DATE, attachments=[("file.txt", "text/plain", b"never transmitted"),
                                    ("other.pdf", "application/pdf", b"never transmitted")])
EXPECTED_INPUT = dict(uid=7, sender="fictional@example.invalid", body="sample",
                      message_id=" <fixture@example.invalid> ",
                      reply_to_message_id="<parent@example.invalid>",
                      date=DATE.isoformat(),
                      attachment=dict(filename="file.txt", media_type="text/plain"))
EXPECTED_RESULT = dict(chat_id="fictional@example.invalid", id=7, text="sample",
                       sender_id="fictional@example.invalid", date=DATE.isoformat(),
                       media_type="text/plain", filename="file.txt", caption=None,
                       buttons=[], out=False, reply_to_msg_id=None,
                       provider_message_id="<fixture@example.invalid>",
                       provider_reply_to_message_id="<parent@example.invalid>")


class FakeTransport:
    def __init__(self):
        self.calls = []

    def fetch(self, *, limit):
        self.calls.append(("page", limit))
        return [ROW]

    def fetch_raw(self, *, uid):
        self.calls.append(("one", uid))
        return ROW if uid == 7 else None


class FakeEvaluator:
    def __init__(self, fail=False, wrong=False):
        self.calls = 0
        self.fail = fail
        self.wrong = wrong

    def __call__(self, raw):
        self.calls += 1
        request = json.loads(raw)
        assert request["version"] == 1
        assert request["operation"] == "adapter.email.read_message"
        assert request["input"] == EXPECTED_INPUT
        assert b"never transmitted" not in raw
        if self.fail:
            raise RuntimeError("fixture refusal")
        result = dict(EXPECTED_RESULT)
        if self.wrong:
            result["text"] = "different"
        return json.dumps(dict(version=1, request_id=request["request_id"], ok=True,
                               result=result)).encode()


async def main():
    old_configured = binding.configured_read_evaluator
    selected = FakeEvaluator()
    selection_calls = []
    def select():
        selection_calls.append(True)
        return selected
    binding.configured_read_evaluator = select
    try:
        legacy = mail.EmailChannel(FakeTransport(), projection_evaluator=None)
        baseline = (await legacy.read_chat("fictional@example.invalid"))[0]

        transport = FakeTransport()
        channel = mail.EmailChannel(transport)
        assert not selection_calls  # only actual ordinary read projection selects
        assert await channel.read_message("other", 7) is None
        assert not selection_calls
        native = (await channel.read_chat("fictional@example.invalid"))[0]
        assert native == baseline and native.date is DATE
        assert await channel.read_message("fictional@example.invalid", 7) == baseline
        assert selection_calls == [True] and selected.calls == 2
        assert transport.calls == [("one", 7), ("page", 100), ("one", 7)]

        for evaluator in [FakeEvaluator(fail=True), FakeEvaluator(wrong=True)]:
            channel = mail.EmailChannel(FakeTransport(), projection_evaluator=evaluator)
            try:
                await channel.read_message("fictional@example.invalid", 7)
            except binding.CoreBindingError:
                pass
            else:
                raise AssertionError("selected Rust error must not fallback")
            assert evaluator.calls == 1
    finally:
        binding.configured_read_evaluator = old_configured

    prior = os.environ.get("USERIO_CORE_READ_VALIDATION")
    os.environ["USERIO_CORE_READ_VALIDATION"] = "python"
    try:
        channel = mail.EmailChannel(FakeTransport())
        assert await channel.read_message("fictional@example.invalid", 7) == baseline
    finally:
        if prior is None:
            del os.environ["USERIO_CORE_READ_VALIDATION"]
        else:
            os.environ["USERIO_CORE_READ_VALIDATION"] = prior
    print("Email SDK runtime binding: legacy/selected parity, exact effect count, rollback and error/no fallback PASS")


if __name__ == "__main__":
    asyncio.run(main())
