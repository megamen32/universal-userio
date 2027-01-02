import json
from pathlib import Path
import test_gmail_imap_native_fixture_reference as wire

FIXTURE=Path(__file__).resolve().parents[1]/"rust/userio-read-store/tests/fixtures/gmail_connected_mime_legacy.json"
SAMPLES={
 "plain":"From: Alice <alice@example.invalid>\r\nSubject: fixture one\r\nDate: Tue, 02 Jan 2024 12:00:00 +0000\r\nContent-Type: text/plain; charset=utf-8\r\n\r\n  hello  \r\n",
 "html":"From: Bob <bob@example.invalid>\r\nSubject: fixture two\r\nDate: invalid\r\nContent-Type: text/html; charset=utf-8\r\n\r\n<html><body><p>First</p><p>second</p></body></html>\r\n",
 "alternative":"From: Carol <carol@example.invalid>\r\nSubject: =?UTF-8?B?0KLQtdC80LA=?=\r\nDate: Tue, 02 Jan 2024 12:00:00 +0000\r\nMIME-Version: 1.0\r\nContent-Type: multipart/alternative; boundary=fixture\r\n\r\n--fixture\r\nContent-Type: text/html; charset=utf-8\r\n\r\n<p>html ignored</p>\r\n--fixture\r\nContent-Type: text/plain; charset=utf-8\r\n\r\nplain chosen\r\n--fixture--\r\n",
}
def reference(monkeypatch):
    cases={}
    monkeypatch.setattr(wire.ac.time,"time",lambda:1730000000.0)
    for name,raw in SAMPLES.items():
        monkeypatch.setattr(wire,"BODY",raw.encode())
        observed=[]
        result=wire.reference(monkeypatch,None,capture=observed)
        cases[name]={"raw":raw,"sender":observed[0]["sender"],"body":observed[0]["body"],"received_at":observed[0]["received_at"],"reconciliation":observed[0]["reconciliation"]}
        assert result["candidate"]=="42:22"
    return cases
def test_actual_connected_gmail_mime_legacy(monkeypatch):
    assert reference(monkeypatch)==json.loads(FIXTURE.read_text())
