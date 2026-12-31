"""Actual legacy modern Gmail empty INBOX initial/reset/repeat, synthetic wire."""
import json
from pathlib import Path
import test_gmail_imap_native_fixture_reference as wire

FIXTURE=Path(__file__).resolve().parents[1]/"rust/userio-read-store/tests/fixtures/gmail_imap_empty_legacy_wire.json"
def test_legacy_empty_initial_epoch_zero_and_repeat(monkeypatch):
    old=wire.MockSocket.sendall
    def empty(socket,data):
        old(socket,data)
        command=socket.turns[-1]["command"]
        if command=="EXAMINE INBOX":
            socket.buffer=bytearray(bytes(socket.buffer).replace(b"* 2 EXISTS",b"* 0 EXISTS"))
            socket.turns[-1]["response"]=socket.turns[-1]["response"].replace("* 2 EXISTS","* 0 EXISTS")
        elif command=="UID SEARCH ALL":
            socket.buffer=bytearray(bytes(socket.buffer).replace(b"* SEARCH 21 22",b"* SEARCH"))
            socket.turns[-1]["response"]=socket.turns[-1]["response"].replace("* SEARCH 21 22","* SEARCH")
    monkeypatch.setattr(wire.MockSocket,"sendall",empty)
    cases={key:wire.reference(monkeypatch,prior) for key,prior in (("initial",None),("reset","41:999"),("existing","42:0"))}
    assert cases==json.loads(FIXTURE.read_text())
    source=(FIXTURE.parents[2]/"src/configured_gmail_connected_vault.rs").read_text()
    assert "SelectedPageCursor::GmailEmptyInitial" in source
