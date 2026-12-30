"""Synthetic parity for the actual legacy export render entry point."""
import json
import pytest

from universal_userio import chat_export, rust_core_binding


ROW = {"received_at": 1.0, "sender": "demo", "direction": "incoming",
       "provider_reply_to": "", "body": "sample", "message_id": "m"}


def render(items, *, include_images=False):
    return chat_export._render_message(ROW, items, {}, "conv", include_images=include_images)


def test_native_caption_is_selected_only_for_visible_ordinary_media(monkeypatch):
    seen = []

    def evaluator(raw):
        call = json.loads(raw)
        seen.append((call["operation"], call["input"]))
        return json.dumps({"version": 1, "request_id": call["request_id"], "ok": True,
                           "result": {"caption": "[нативная подпись]"}}).encode()

    monkeypatch.setattr(rust_core_binding, "configured_read_evaluator", lambda: evaluator)
    items = [{"kind": "photo", "filename": "omitted.jpg"}, {"kind": "telegram_routing"},
             {"kind": "voice"}, {"kind": "document", "filename": "Пример.pdf",
              "content_type": "application/pdf", "size": 37, "idx": 2}]
    lines = render(items)
    assert seen == [("chat_export.attachment_caption", {"kind": "document",
        "filename": "Пример.pdf", "content_type": "application/pdf", "size_decimal": "37"})]
    assert lines[-1] == "[нативная подпись] → /v1/conversations/conv/media/m/raw?attachment_index=2"


def test_invalid_selected_caption_does_not_fall_back(monkeypatch):
    def evaluator(raw):
        call = json.loads(raw)
        return json.dumps({"version": 1, "request_id": call["request_id"], "ok": True,
                           "result": {"caption": 123}}).encode()
    monkeypatch.setattr(rust_core_binding, "configured_read_evaluator", lambda: evaluator)
    with pytest.raises(rust_core_binding.CoreBindingError):
        render([{"kind": "document", "filename": "file.txt"}])


@pytest.mark.parametrize("kind,filename,mime,size", [
    ("DOCUMENT", "Пример №1.pdf", "application/pdf", 37),
    ("photo", "", "", 0),
    ("unknown", "", "text/plain", None),
    ("file", "x", "", 2**90),
    ("sticker", "", "", -7),
])
def test_native_vs_explicit_python_reference(monkeypatch, kind, filename, mime, size):
    native = pytest.importorskip("_userio_core")
    item = {"kind": kind, "filename": filename, "content_type": mime, "size": size, "idx": 1}
    monkeypatch.setattr(rust_core_binding, "configured_read_evaluator", lambda: None)
    reference = render([item], include_images=True)
    monkeypatch.setattr(rust_core_binding, "configured_read_evaluator", lambda: native.evaluate)
    assert render([item], include_images=True) == reference
