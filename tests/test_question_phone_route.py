import json
import pytest

from universal_userio.question_phone_route import QuestionCallRoute, UnknownAdmission


class FakeAsterisk:
    def __init__(self): self.dials = []
    def dial(self, **kwargs):
        self.dials.append(kwargs)
        return {"call_id": kwargs["call_id"]}


def make(tmp_path, enabled=True):
    return QuestionCallRoute(tmp_path / "calls.sqlite", FakeAsterisk(),
                             account="phone-owner", destination="owner", actor="owner",
                             enabled=enabled)


def test_one_question_is_dialled_once_and_receipt_is_bound(tmp_path):
    phone = FakeAsterisk(); route = QuestionCallRoute(tmp_path / "x.db", phone,
        account="phone-owner", destination="owner", actor="owner", enabled=True)
    admitted = route.admit("req-1", "try?", ["yes", "no"], "attempt-1", not_after=100)
    assert route.dial(admitted, now=1)["call_id"] == admitted.call_id
    assert route.dial(admitted, now=2)["call_id"] == admitted.call_id
    assert len(phone.dials) == 1
    result = route.event(admitted.call_id, "req-1", "attempt-1", "yes", method="dtmf", readback=True, confirmed=True)
    assert result["protocol"] == "noticeplace.question.v1"
    assert result["confirmation"] is True and result["value"] == "yes"


def test_restart_and_unknown_never_redial(tmp_path):
    phone = FakeAsterisk(); db = tmp_path / "x.db"
    first = QuestionCallRoute(db, phone, account="phone-owner", destination="owner", actor="owner", enabled=True)
    a = first.admit("req-1", "try?", ["yes"], "attempt-1", not_after=100)
    first.mark_unknown(a)
    second = QuestionCallRoute(db, phone, account="phone-owner", destination="owner", actor="owner", enabled=True)
    assert second.dial(second.readback("attempt-1"), now=1)["status"] == "unknown"
    assert not phone.dials


def test_queue_obeys_exclusive_deadline_and_confirmation_is_required(tmp_path):
    phone = FakeAsterisk(); route = make(tmp_path)
    a = route.admit("req-1", "try?", ["yes"], "attempt-1", not_after=10)
    assert route.dial(a, now=10)["status"] == "expired"
    assert not phone.dials
    b = route.admit("req-2", "try?", ["yes"], "attempt-2", not_after=100)
    route.dial(b, now=1)
    assert route.event(b.call_id, "req-2", "attempt-2", "yes", method="speech", readback=True, confirmed=False)["status"] == "no_answer"


def test_disabled_and_unknown_admission_fail_closed(tmp_path):
    route = make(tmp_path, enabled=False)
    with pytest.raises(UnknownAdmission): route.admit("req-1", "q", ["a"], "a-1", not_after=100)
