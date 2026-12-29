"""Additional synthetic boundary sequences for the question phone gateway."""
import threading
import time
from dataclasses import replace

from universal_userio.question_phone_route import QuestionCallRoute

from test_question_phone_gateway import (
    CONFIG, FakeAsterisk, admission, ask, gateway, route_for,
)


def test_restart_after_originate_loss_never_reoriginates(tmp_path, gateway):
    asterisk = FakeAsterisk([("dtmf", "1"), ("dtmf", "1")])
    route = route_for(tmp_path, gateway(asterisk, drop_on_listen=True))
    assert ask(route)["state"] == "unknown"
    restarted = QuestionCallRoute(tmp_path / "calls.sqlite3", route.adapter, CONFIG)
    assert restarted.dial("att-1")["state"] == "unknown"
    assert len(asterisk.commands) == 1


def test_two_concurrent_drains_share_one_claim(tmp_path, gateway):
    asterisk = FakeAsterisk([("dtmf", "1"), ("dtmf", "1")])
    route_a = route_for(tmp_path, gateway(asterisk))
    route_a.admit(admission("shared"))
    route_b = QuestionCallRoute(tmp_path / "calls.sqlite3", route_a.adapter, CONFIG)
    threads = [threading.Thread(target=r.drain) for r in (route_a, route_b)]
    for t in threads:
        t.start()
    for t in threads:
        t.join()
    assert route_a.readback("shared")["state"] == "confirmed"
    assert len(asterisk.commands) == 1


def test_gateway_clock_behind_allows_admitted_call(tmp_path, gateway):
    asterisk = FakeAsterisk([("dtmf", "1"), ("dtmf", "1")])
    gw = gateway(asterisk, clock=lambda: time.time() - 90)
    assert ask(route_for(tmp_path, gw))["state"] == "confirmed"


def test_same_attempt_or_request_with_changed_identity_conflicts(tmp_path, gateway):
    route = route_for(tmp_path, gateway(FakeAsterisk()))
    route.admit(admission("same"))
    changed_request = admission("same")
    changed_request["request_id"] = "req-other"
    try:
        route.admit(changed_request)
    except Exception as exc:
        assert "conflict" in str(exc)
    else:
        raise AssertionError("changed request identity was accepted")
    changed_attempt = admission("other")
    changed_attempt["request_id"] = "req-same"
    try:
        route.admit(changed_attempt)
    except Exception as exc:
        assert "conflict" in str(exc)
    else:
        raise AssertionError("changed attempt identity was accepted")


def test_switch_off_while_admitted_then_restart_does_not_dial(tmp_path, gateway):
    asterisk = FakeAsterisk([("dtmf", "1"), ("dtmf", "1")])
    gw = gateway(asterisk)
    route = route_for(tmp_path, gw)
    route.admit(admission("off"))
    route.config = replace(CONFIG, enabled=False)
    route.drain()
    assert route.readback("off")["state"] == "not_dialled"
    restarted = QuestionCallRoute(tmp_path / "calls.sqlite3", route.adapter, CONFIG)
    assert restarted.dial("off")["state"] == "not_dialled"
    assert asterisk.commands == []


def test_hangup_racing_confirmation_is_single_terminal_no_answer(tmp_path, gateway):
    asterisk = FakeAsterisk([("dtmf", "1"), ("hangup", "")])
    view = ask(route_for(tmp_path, gateway(asterisk)))
    assert view["state"] == "no_answer"
    assert len(asterisk.commands) == 1


def test_not_after_expiry_during_line_wait_is_not_dialled(tmp_path, gateway):
    asterisk = FakeAsterisk(answer=False)
    now = [time.time()]
    route = route_for(tmp_path, gateway(asterisk, clock=lambda: now[0]))
    route.admit(admission("expired", not_after=now[0] + 1))
    now[0] += 2
    view = route.dial("expired")
    assert view["state"] == "refused"
    assert asterisk.commands == []
