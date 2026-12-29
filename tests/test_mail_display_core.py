"""Synthetic Gmail display formatting at the existing ingress composition."""
import json
from pathlib import Path
import sys
from types import SimpleNamespace

import pytest

from universal_userio.channels.gmail import GmailMessage, readable_message_body
from universal_userio import gmail_ingress

ROWS = json.loads((Path(__file__).resolve().parents[1] /
    "rust/userio-core/tests/fixtures/mail_display_v1.json").read_text())


def message(row):
    return GmailMessage("synthetic-id", "synthetic-fetch", "sender@example.test",
                        row["body"], row["subject"], row["mailbox"], "synthetic-parent")


def payload(row):
    return {"identity":row["identity"], "subject":row["subject"], "body":row["body"]}


def reference_evaluator(raw):
    request = json.loads(raw)
    assert request["operation"] == "mail.present_body"
    row = next(row for row in ROWS if request["input"] == payload(row))
    return json.dumps({"version":1,"request_id":request["request_id"],"ok":True,
                       "result":{"text":row["expected"]}}, ensure_ascii=False).encode()


def check_actual_mail_display(tmp_path, monkeypatch, evaluator):
    observed, deliveries = [], []
    def selected(raw):
        request = json.loads(raw)
        assert request["operation"] == "mail.present_body"
        observed.append(request["input"])
        return evaluator(raw)
    accounts_file=tmp_path/"accounts.txt"
    accounts_file.write_text("fixture\n")
    monkeypatch.setenv("USERIO_API_TOKEN", "synthetic-unused-token")
    monkeypatch.setenv("USERIO_GMAIL_ACCOUNTS_FILE", str(accounts_file))
    monkeypatch.setenv("USERIO_CORE_READ_VALIDATION", "rust")
    monkeypatch.setitem(sys.modules, "_userio_core", SimpleNamespace(evaluate=selected))
    monkeypatch.setattr(gmail_ingress, "himalaya_mailbox_addresses", lambda *_: {"fixture":""})
    monkeypatch.setattr(gmail_ingress, "HimalayaReader", lambda *_args, **_kwargs: object())
    def poll_once(sink, readers, *, limit):
        assert list(readers)==["fixture"]
        # Only the already-owned account bindings are synthetic here. No
        # provider, HTTP transport, notification or actual cursor is touched.
        sink._mail_account_bindings={gmail_ingress._source(row["account"].strip()):"fixture-owned-account" for row in ROWS}
        sink.send_message=lambda **fields: deliveries.append(fields)
        # Selection must remain frozen at composition, not re-read per message.
        monkeypatch.setenv("USERIO_CORE_READ_VALIDATION", "python")
        for row in ROWS:
            sink.send(row["account"].strip(), message(row))
        return len(ROWS)
    monkeypatch.setattr(gmail_ingress, "poll_once", poll_once)
    assert gmail_ingress.main(["--once"]) == 0
    assert [row["body"] for row in deliveries] == [row["expected"] for row in ROWS]
    assert all(row["account_id"]=="fixture-owned-account" and row["message_id"]=="synthetic-id"
               and row["peer_id"]=="sender@example.test" and row["provider_reply_to"]=="synthetic-parent"
               and row["provider_thread_id"]=="synthetic-parent" for row in deliveries)
    assert observed == [payload(row) for row in ROWS]


@pytest.mark.parametrize("row", ROWS, ids=lambda row:row["id"])
def test_legacy_mail_display_parity(row):
    assert readable_message_body(message(row), row["account"]) == row["expected"]


def test_actual_mail_runtime_uses_selected_display(tmp_path, monkeypatch):
    check_actual_mail_display(tmp_path, monkeypatch, reference_evaluator)


@pytest.mark.parametrize("mode", ["wrong-id", "malformed", "nontext", "extra", "exception"])
def test_selected_display_failure_never_posts_or_falls_back(mode):
    from universal_userio.rust_core_binding import CoreBindingError
    seen, deliveries = [], []
    row = ROWS[0]
    def evaluate(raw):
        request=json.loads(raw)
        seen.append(request["input"])
        if mode=="exception": raise RuntimeError("fictional-private-error")
        if mode=="malformed": return b"not-json"
        result={"text":row["expected"]}
        if mode=="nontext": result["text"]=False
        if mode=="extra": result["extra"]="fictional"
        return json.dumps({"version":1,"request_id":"wrong" if mode=="wrong-id" else request["request_id"],
                           "ok":True,"result":result}).encode()
    sink=gmail_ingress.UserIOIngressClient("http://fixture.invalid", "synthetic-unused-token", mail_body_evaluator=evaluate)
    sink._mail_account_bindings={"gmail:fixture":"fixture-owned-account"}
    sink.send_message=lambda **fields: deliveries.append(fields)
    with pytest.raises(ValueError, match="registered mail account binding required"):
        sink.send("unowned", message(row))
    assert seen == deliveries == []
    with pytest.raises(CoreBindingError, match="^unknown$"):
        sink.send("fixture", message(row))
    assert seen == [payload(row)] and deliveries == []


def test_missing_mailbox_identity_rejected_before_selected_display():
    item=GmailMessage("synthetic-id","synthetic-fetch","sender@example.test","text")
    with pytest.raises(ValueError, match="neither mailbox address nor account ref"):
        readable_message_body(item, evaluator=lambda _:pytest.fail("identity missing"))
