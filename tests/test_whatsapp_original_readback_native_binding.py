"""Original WhatsApp readback uses current registered owner/account only."""
import hashlib
import json
from types import SimpleNamespace
import pytest

from universal_userio.provider_readback import original_provider_receipt

USER, ACCOUNT, PEER = "fixture-user", "whatsapp:fixture:account-1", "fixture@s.whatsapp.net"
DRAFT = SimpleNamespace(id="fixture-draft", body="fictional draft body")
BODY_HASH = hashlib.sha256(DRAFT.body.encode()).hexdigest()
ATTEMPT = DRAFT.id + ":2"
MESSAGE = "FIXTURE_NATIVE_12345678"
BINDING = {"version":1,"attempt_id":ATTEMPT,"account_ref":ACCOUNT,
           "peer_id":PEER,"body_sha256":BODY_HASH,"generation":2}
STATE = {"attempt_id":ATTEMPT,"account_ref":ACCOUNT,"chat_id":PEER,
         "state":"sent","body_sha256":BODY_HASH,"reply_id":"","message_id":MESSAGE,
         "opaque":"fictional unrelated metadata"}


def invoke(state=STATE, *, binding=BINDING, result=None, selected=True, allow=True):
    reads, native = [], []

    def read(**scope):
        reads.append(scope)
        return state

    def evaluate(raw):
        request=json.loads(raw)
        operation,data=request["operation"],request["input"]
        native.append((operation,data))
        assert operation=="whatsapp.validate_original_readback"
        valid=(data["state"]=="sent" and data["expected_body_sha256"]==data["observed_body_sha256"]
               and data["reply_absent"] is True and isinstance(data["message_id"],str)
               and 8<=len(data["message_id"])<=128
               and all(c.isascii() and (c.isalnum() or c in "_-") for c in data["message_id"]))
        answer={"message_id":data["message_id"] if valid else None} if result is None else result
        return json.dumps({"version":1,"request_id":request["request_id"],"ok":True,"result":answer}).encode()

    store=SimpleNamespace(
        accounts=lambda *,user_id:[{"id":ACCOUNT,"provider":"whatsapp","enabled":allow,
            "capabilities":["read"],"credential_ref":"whatsapp-qr:fixture"}],
        draft_delivery_state=lambda draft_id,*,user_id:{"generation":2,"evidence":{
            "whatsapp_connector_claim":binding}},
        _core_read_evaluator=evaluate if selected else None)
    service=SimpleNamespace(_store=store,whatsapp_outbox=SimpleNamespace(original_send_status=read))
    conv={"source":"whatsapp","account_ref":ACCOUNT,"peer_id":PEER}
    try:
        value=original_provider_receipt(service,DRAFT,conv,user_id=USER)
        error=None
    except RuntimeError as exc:
        value,error=None,str(exc)
    return value,error,reads,native


def test_selected_readback_validates_original_attempt_without_replaying_or_passing_body():
    receipt,error,reads,native=invoke()
    assert receipt==MESSAGE and error is None
    assert reads==[{"chat_id":PEER,"user_id":USER,"account_ref":ACCOUNT,"attempt_id":ATTEMPT}]
    assert native==[("whatsapp.validate_original_readback",{
        "state":"sent","expected_body_sha256":BODY_HASH,"observed_body_sha256":BODY_HASH,
        "reply_absent":True,"message_id":MESSAGE})]
    assert DRAFT.body not in json.dumps(native) and "fictional unrelated" not in json.dumps(native)
    legacy,legacy_error,legacy_reads,legacy_native=invoke(selected=False)
    assert legacy==receipt and legacy_error is None and legacy_reads==reads and legacy_native==[]


@pytest.mark.parametrize("changed", [
    {"state":"pending"}, {"state":"unknown"}, {"state":"not_submitted"},
    {"body_sha256":"a"*64}, {"body_sha256":"fictional unrelated opaque"},
    {"reply_id":"fictional reply"}, {"reply_id":None}, {"message_id":"short"},
    {"message_id":"not safe!"},
])
def test_unconfirmed_or_malformed_receipt_never_confirms_or_replays(changed):
    for selected in (True,False):
        receipt,error,reads,native=invoke({**STATE,**changed},selected=selected)
        assert receipt is None and error is None and len(reads)==1
        if selected:
            assert len(native)==1
        else:
            assert native==[]


@pytest.mark.parametrize("changed", [{"attempt_id":"other"},{"account_ref":"foreign"},{"chat_id":"foreign"}])
def test_foreign_durable_journal_identity_refuses_before_native(changed):
    receipt,error,reads,native=invoke({**STATE,**changed})
    assert receipt is None and error=="WhatsApp original journal identity conflict" and len(reads)==1
    assert native==[]


def test_original_pinned_claim_and_registered_read_are_required_before_bridge():
    for kwargs in ({"binding":{**BINDING,"generation":1}},{"allow":False}):
        receipt,error,reads,native=invoke(**kwargs)
        assert receipt is None and error is None and reads==native==[]


def test_malformed_native_result_or_invented_positive_remains_unknown():
    for result in ({"message_id":None},{"message_id":"invented_receipt"},{"message_id":MESSAGE,"extra":True},
                   {"message_id":17},{}):
        receipt,error,reads,native=invoke(result=result)
        assert receipt is None and error is None and len(reads)==len(native)==1
    # Native true alone cannot substitute a different body or a reply
    # for the exact originally approved plain draft.
    for state in ({**STATE,"body_sha256":"a"*64},{**STATE,"reply_id":"different"}):
        receipt,error,reads,native=invoke(state,result={"message_id":MESSAGE})
        assert receipt is None and error is None and len(reads)==len(native)==1
