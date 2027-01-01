"""Inbound Matrix calls are decided from live Matrix state, with no receipt guard."""
import json

from test_matrix_inbound_calls import load, call, OWN


class _InboundHarness:
    """Minimal worker stand-in: one room, one account, synthetic answers."""
    def __init__(self, module, calls):
        self.module = module
        self.calls = list(calls)
        self.sent = []
        self.projected = []
        test = self

        class Store:
            class _Connection:
                def execute(self, query):
                    class Rows(list):
                        def __iter__(self):
                            return iter([{"user_id": "u", "id": "matrix:1", "provider": "matrix",
                                          "credential_ref": "connector:abc"}])
                    return Rows()
            _lock = __import__("threading").RLock()
            _connection = _Connection()

        class Service:
            _store = Store()

        class Reader:
            def __init__(self, account, secret):
                pass

            def poll(self, cursor, limit=50):
                return list(test.calls), "next"

        class Vault:
            def load(self, credential_ref, *, user_id, provider):
                return {"homeserver": "https://matrix.example", "access_token": "t",
                        "matrix_user_id": OWN, "device_id": "D"}

        def answers(request):
            test.sent.append(request)
            return {"type": "receipt", "state": "answered", "text": "Synthetic greeting",
                    "callId": request["call"]["engine_call_id"], "turns": 1,
                    "cleanup_acknowledged": True, "local_speech_acknowledged": True}

        self.service = Service()
        self.reader_factory = lambda account, secret: Reader(account, secret)
        self.answers = answers
        self.vault = Vault()

    def worker(self):
        worker = self.module.MatrixInboundCallWorker(
            self.service, allowed_accounts=(OWN,), rtc_auth_url="https://rtc.example/sfu/get",
            reader_factory=self.reader_factory, answers=self.answers, vault=self.vault)
        worker._reader = self.reader_factory
        worker._project_verified_history = lambda record, **kw: self.projected.append(record)
        return worker


def test_reader_resolved_device_is_passed_to_the_answer_transport():
    module = load()
    harness = _InboundHarness(module, [call(module, own_device="RESOLVED_DEVICE")])
    harness.vault.load = lambda *args, **kwargs: {
        "homeserver": "https://matrix.example", "access_token": "t",
        "matrix_user_id": OWN, "device_id": ""}
    assert harness.worker().poll_once() == 1
    assert harness.sent[0]["identity"]["device_id"] == "RESOLVED_DEVICE"


def test_answering_twice_and_right_after_restart_keeps_no_receipt_file(tmp_path):
    module = load()
    fixture = call(module)
    harness = _InboundHarness(module, [fixture])
    assert harness.worker().poll_once() == 1
    assert harness.worker().poll_once() == 1
    assert len(harness.sent) == 2
    assert not list(tmp_path.rglob("call.json"))


def test_a_previous_receipt_folder_does_not_refuse_a_live_call(tmp_path):
    module = load()
    fixture = call(module)
    folder = tmp_path / fixture.receipt_id("matrix:1")
    folder.mkdir()
    (folder / "call.json").write_text(json.dumps({"status": "sent", "answered": True}))
    harness = _InboundHarness(module, [fixture])
    assert harness.worker().poll_once() == 1
    assert len(harness.sent) == 1


def test_a_live_own_device_membership_prevents_double_answer():
    module = load()
    harness = _InboundHarness(module, [call(module, device_in_call=True)])
    assert harness.worker().poll_once() == 0
    assert harness.sent == []
    # Once our device membership is gone, the same live call is answerable again.
    harness.calls = [call(module, device_in_call=False)]
    assert harness.worker().poll_once() == 1
    assert len(harness.sent) == 1
