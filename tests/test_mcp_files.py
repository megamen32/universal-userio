import base64

import pytest

from universal_userio.contracts import ChannelFile
from universal_userio.mcp_files import mcp_attachment, max_mcp_file_bytes


def test_mcp_text_attachment_has_extracted_text_and_embedded_resource():
    file=ChannelFile("notes.txt","text/plain",b"hello secretary")
    metadata,blocks=mcp_attachment(file)
    assert metadata["text"]=="hello secretary"
    assert blocks[0]["type"]=="text" and "hello secretary" in blocks[0]["text"]
    assert blocks[1]["type"]=="resource"
    assert base64.b64decode(blocks[1]["resource"]["blob"])==file.data
    assert blocks[1]["resource"]["mimeType"]=="text/plain"


def test_mcp_pdf_is_embedded_as_bounded_resource():
    file=ChannelFile("report.pdf","application/pdf",b"%PDF-1.7\nsource")
    metadata,blocks=mcp_attachment(file)
    assert metadata["delivery"]=="embedded_resource"
    assert len(blocks)==1 and blocks[0]["type"]=="resource"
    assert base64.b64decode(blocks[0]["resource"]["blob"])==file.data


def test_csv_uses_anydoc_markdown_extraction():
    metadata,blocks=mcp_attachment(ChannelFile("contacts.csv","text/csv",b"Name,Role\nAda,Engineer\n"))
    assert metadata["extraction"]=="firecrawl-anydoc"
    assert "Ada" in metadata["text"] and "Engineer" in metadata["text"]
    assert any(block["type"]=="resource" for block in blocks)


def test_image_opt_out_omits_all_image_bytes():
    image=ChannelFile("photo.jpg","image/jpeg",b"synthetic-image")
    metadata,blocks=mcp_attachment(image,include_images=False)
    assert metadata["delivery"]=="text_only"
    assert blocks==[]


def test_video_frames_and_transcript_respect_image_opt_out(monkeypatch):
    from universal_userio import mcp_files
    monkeypatch.setattr(mcp_files,"_video_blocks",lambda data,include_images: (
        {"frame_count":int(include_images),"frames":[{"time_seconds":1.0}] if include_images else [],"duration_seconds":4.0,
         "transcription_status":"completed"},
        [{"type":"image","data":"ZmFrZQ==","mimeType":"image/jpeg"}] if include_images else
        [{"type":"text","text":"Расшифровка видео: привет"}],
    ))
    video=ChannelFile("clip.mp4","video/mp4",b"synthetic-video")
    metadata,blocks=mcp_attachment(video,include_images=False)
    assert metadata["transcription_status"]=="completed"
    assert metadata["frame_count"]==0
    assert metadata["delivery"]=="text_only"
    assert [block["type"] for block in blocks]==["text"]


def test_video_extracts_four_evenly_spaced_frames_and_uses_existing_transcriber(monkeypatch):
    from types import SimpleNamespace
    from universal_userio import mcp_files
    import universal_userio.messenger_max_media as media
    monkeypatch.setattr(mcp_files.subprocess,"run",lambda *args,**kwargs:
        SimpleNamespace(returncode=0,stdout=b"8.0"))
    commands=[]
    def ffmpeg(args,data,*,timeout,output_limit):
        commands.append(args)
        return b"synthetic-frame" if "mjpeg" in args else b"synthetic-audio"
    monkeypatch.setattr(mcp_files,"_ffmpeg_output",ffmpeg)
    monkeypatch.setattr(media,"transcribe",lambda data,mime,*,filename:
        {"transcript":"recognized words","partial":False})
    metadata,blocks=mcp_files._video_blocks(b"synthetic-video",include_images=True)
    assert [frame["time_seconds"] for frame in metadata["frames"]]==[1.0,3.0,5.0,7.0]
    assert metadata["transcription_status"]=="completed"
    assert metadata["transcription_partial"] is False
    assert blocks[0]["type"]=="text" and "recognized words" in blocks[0]["text"]
    assert sum(block["type"]=="image" for block in blocks)==4
    assert len(commands)==5


def test_video_stays_downloadable_when_ffprobe_is_unavailable(monkeypatch):
    from universal_userio import mcp_files
    def missing(*args, **kwargs):
        raise FileNotFoundError("ffprobe")
    monkeypatch.setattr(mcp_files.subprocess, "run", missing)
    metadata, blocks = mcp_attachment(ChannelFile("clip.mp4", "video/mp4", b"synthetic-video"))
    assert metadata["media_status"] == "unavailable"
    assert metadata["transcription_status"] == "unavailable"
    assert metadata["delivery"] == "embedded_resource"
    assert len(blocks) == 1 and blocks[0]["type"] == "resource"


@pytest.mark.parametrize("file",[
    ChannelFile("large.pdf","application/pdf",b"x"*(max_mcp_file_bytes()+1)),
    ChannelFile("script.exe","application/octet-stream",b"MZ"),
])
def test_mcp_resource_rejects_oversized_and_non_document_bytes(file):
    with pytest.raises(ValueError):mcp_attachment(file)


def check_actual_attachment_presentation(tmp_path, monkeypatch, evaluator):
    """Actual public MCP resource downloads with a synthetic in-process adapter."""
    import json
    import sys
    from types import SimpleNamespace
    from universal_userio.adapters import TelegramChannelAdapter
    from universal_userio.mcp_surface import UserIOMcpSurface
    from universal_userio.service import UserIOService
    from universal_userio.store import SQLiteUserIOStore

    rows = [
        (ChannelFile("fixture.TXT", "TEXT/PLAIN; charset=UTF-8", b"tiny fixture"),
         False, "utf8", "embedded_resource"),
        (ChannelFile("fixture.MP4", "text/plain", b"tiny fixture"),
         False, "utf8", "text_only"),
        (ChannelFile("fixture.TXT", "image/jpeg", b"tiny fixture"),
         False, "utf8", "text_only"),
        (ChannelFile("fixture.CSV", "text/csv", b"tiny fixture"),
         False, "firecrawl-anydoc", "embedded_resource"),
    ]
    seen = []
    sequence = []
    downloads = []
    selected = [rows[0][0]]
    def evaluate(raw):
        req = json.loads(raw)
        sequence.append(req["operation"])
        if req["operation"] == "limits.resolve":
            assert set(req["input"]) == {"environment", "saved"}
            assert req["input"]["saved"] == {}
        else:
            assert req["operation"] == "attachment.presentation"
            assert set(req["input"]) == {"mime", "suffix"}
            seen.append(req["input"])
        return evaluator(raw)
    def download(self, **kwargs):
        downloads.append(kwargs)
        return selected[0]

    monkeypatch.setenv("USERIO_CORE_READ_VALIDATION", "rust")
    monkeypatch.setenv("USERIO_CONNECTORS_V1", "[]")
    monkeypatch.setitem(sys.modules, "_userio_core", SimpleNamespace(evaluate=evaluate))
    monkeypatch.setattr(TelegramChannelAdapter, "download_for_ai", download)
    from universal_userio import mcp_files
    monkeypatch.setattr(mcp_files, "_extract_anydoc", lambda data, filename: data.decode())
    # These fixtures never enter OCR or video extraction, including overlapping
    # MIME/suffix flags. Do not permit external tools if precedence changes.
    def unexpected_effect(*args, **kwargs):
        raise AssertionError("unexpected media worker")
    monkeypatch.setattr(mcp_files, "run_ocr", unexpected_effect)
    monkeypatch.setattr(mcp_files, "_video_blocks", unexpected_effect)
    store = SQLiteUserIOStore(tmp_path / "fixture.sqlite")
    try:
        service = UserIOService(store, None, None)
        assert service.connector_registry.read_evaluator is evaluate
        surface = UserIOMcpSurface(store, service)
        def call(include_images=False):
            return surface.dispatch("userio.channels.download", {
                "file_ref":"telegram:fixture-only", "mode":"mcp_resource",
                "include_images":include_images})
        for file, include, extraction, delivery in rows:
            selected[0] = file
            result = call(include)
            assert result["ok"] and result["file"]["extraction"] == extraction
            assert result["file"]["delivery"] == delivery
            assert result["file"]["text"] == "tiny fixture"
            blocks = result["_mcp_content_blocks"]
            assert any(block["type"] == "resource" for block in blocks) == (delivery == "embedded_resource")
            assert not any(block["type"] == "image" for block in blocks)
        selected[0] = ChannelFile("invalid.pdf", "text/plain", b"not a pdf")
        assert call() == {"ok":False, "error":"invalid_pdf_signature",
                            "next_step":"Fix the reported argument and call the same tool again.",
                            "retry_allowed":True}
        selected[0] = ChannelFile("invalid.rtf", "text/plain", b"not an rtf")
        assert call() == {"ok":False, "error":"invalid_rtf_signature",
                            "next_step":"Fix the reported argument and call the same tool again.",
                            "retry_allowed":True}
        selected[0] = ChannelFile("fixture.bin", "application/octet-stream", b"tiny")
        assert call() == {"ok":False, "error":"unsupported_mcp_document_type",
                            "next_step":"Fix the reported argument and call the same tool again.",
                            "retry_allowed":True}
        assert len(downloads) == 7
        # Both cap reads remain before classification. Invalid signatures still
        # stop before attachment.presentation, despite selecting both commands.
        pair = ["limits.resolve", "limits.resolve"]
        triple = [*pair, "attachment.presentation"]
        assert sequence == triple * 4 + pair * 2 + triple
        assert seen == [
            {"mime":"text/plain", "suffix":".txt"},
            {"mime":"text/plain", "suffix":".mp4"},
            {"mime":"image/jpeg", "suffix":".txt"},
            {"mime":"text/csv", "suffix":".csv"},
            {"mime":"application/octet-stream", "suffix":".bin"},
        ]
        assert store._connection.execute("SELECT count(*) FROM attachment_search_revision").fetchone()[0] == 0
        assert store._connection.execute("SELECT count(*) FROM attachment_search_text").fetchone()[0] == 0
    finally:
        store.close()


def reference_attachment_evaluator(raw):
    import json
    req = json.loads(raw)
    if req["operation"] == "limits.resolve":
        from universal_userio.limits import Limits
        defaults = Limits()
        values = {field: hex(getattr(defaults, field)) for field in defaults.__dataclass_fields__}
        assert req["input"]["saved"] == {}
        for field, wire in req["input"]["environment"].items():
            if wire is not None and int(wire, 16) > 0:
                values[field] = wire
        return json.dumps({"version":1, "request_id":req["request_id"],
                           "ok":True, "result":{"limits":values}}).encode()
    assert req["operation"] == "attachment.presentation"
    mime, suffix = req["input"]["mime"], req["input"]["suffix"]
    flags = {
        "image":mime == "image/jpeg",
        "video":suffix == ".mp4",
        "text":mime == "text/plain" or suffix == ".txt",
        "document":mime == "text/csv" or suffix == ".csv",
    }
    return json.dumps({"version":1, "request_id":req["request_id"],
                       "ok":True, "result":flags}).encode()


def test_actual_attachment_presentation_uses_selected_core(tmp_path, monkeypatch):
    check_actual_attachment_presentation(tmp_path, monkeypatch, reference_attachment_evaluator)

@pytest.mark.parametrize("flags", [
    {"image":False, "video":False, "text":True, "document":False},
    {"image":True, "video":False, "text":1, "document":False},
    {"image":True, "video":False, "text":True},
    {"image":True, "video":False, "text":True, "document":False, "extra":False},
])
def test_invalid_attachment_flags_fail_closed_before_binary_presentation(flags):
    import json
    from universal_userio.rust_core_binding import CoreBindingError
    def evaluate(raw):
        req = json.loads(raw)
        return json.dumps({"version":1, "request_id":req["request_id"],
                           "ok":True, "result":flags}).encode()
    with pytest.raises(CoreBindingError):
        mcp_attachment(ChannelFile("fixture.txt", "image/jpeg", b"tiny"),
                       include_images=False, evaluator=evaluate)


def test_selected_unsupported_presentation_is_not_fallback():
    import json
    def evaluate(raw):
        req = json.loads(raw)
        return json.dumps({"version":1, "request_id":req["request_id"], "ok":True,
                           "result":{"image":False,"video":False,"text":False,"document":False}}).encode()
    with pytest.raises(ValueError, match="^unsupported_mcp_document_type$"):
        mcp_attachment(ChannelFile("fixture.txt", "text/plain", b"tiny"), evaluator=evaluate)


def check_attachment_presentation_matrix(evaluator):
    # Every existing MIME/suffix choice, including all overlaps and unknown
    # tokens, follows the exact independent reference flags.
    from universal_userio import mcp_files as media
    mimes = sorted(media._TEXT_TYPES | media._IMAGE_TYPES | media._VIDEO_TYPES |
                   media._DOCUMENT_TYPES | {"application/octet-stream", "", "fixture/unsupported"})
    suffixes = sorted(media._TEXT_SUFFIXES | media._VIDEO_SUFFIXES |
                      media._DOCUMENT_SUFFIXES | {"", ".bin", ".fixture"})
    for mime in mimes:
        for suffix in suffixes:
            assert media._presentation(mime, suffix, evaluator=evaluator) == media._presentation(mime, suffix)
