"""Owner question calls over a fake Asterisk: admission, dial fence, readback.

Synthetic only: no provider, no number, no real call. Case IDs refer to
.planning/rust-migration-voice.md "Phone-call acceptance cases".
"""
import sqlite3
import threading

import pytest

from universal_userio.question_call_core import Config, Conflict, Refused, PROTOCOL
from universal_userio.question_phone_route import QuestionCallRoute, route_for

CONFIG = Config(enabled=True, account_ref='phone:fixture-gateway', target_ref='agentcall.configured_owner',
                actor='fixture-owner', store_generation='gen-1')
YES = {'kind': 'input', 'method': 'dtmf', 'value': '1'}


class Clock:
    def __init__(self, now=1000.0): self.now = now
    def __call__(self): return self.now


class Crash(BaseException):
    """Process death between the provider effect and the local record."""


class FakeAsterisk:
    def __init__(self, clock, script=(), outcome='answered', fail=None, on_listen=None):
        self.clock, self.script, self.outcome, self.fail = clock, list(script), outcome, fail
        self.on_listen = on_listen
        self.originated, self.said, self.hangups = [], [], 0
        self.lock = threading.Lock()

    def originate(self, spec):
        assert self.clock() < spec['not_after'], 'dialled at or after not_after'
        with self.lock:
            self.originated.append(dict(spec))
        if self.fail is not None:
            raise self.fail
        if self.outcome != 'answered':
            return {'outcome': self.outcome}
        return {'outcome': 'answered', 'handle': self}

    def say(self, text): self.said.append(text)

    def listen(self):
        if self.on_listen: self.on_listen()
        return self.script.pop(0) if self.script else {'kind': 'hangup'}

    def hangup(self): self.hangups += 1


def payload(request='req-1', attempt='att-1', not_after=2000.0, **extra):
    body = {'protocol': PROTOCOL, 'request_id': request, 'attempt_id': attempt, 'not_after': not_after,
            'question': 'Deploy the fix now?',
            'choices': [{'value': 'yes', 'label': 'да'}, {'value': 'no', 'label': 'нет'}],
            'store_generation': CONFIG.store_generation,
            'expected_binding': {'actor_id': CONFIG.actor, 'account_ref': CONFIG.account_ref,
                                 'target_ref': CONFIG.target_ref}}
    body.update(extra)
    return body


def route(path, phone, clock, config=CONFIG):
    path.mkdir(parents=True, exist_ok=True)
    return QuestionCallRoute(path / 'question-calls.sqlite', phone, config, clock=clock)


def test_one_question_one_dial_one_bound_confirmed_answer(tmp_path):
    clock = Clock(); phone = FakeAsterisk(clock, [{'kind': 'input', 'method': 'dtmf', 'value': '2'}, YES])
    r = route(tmp_path, phone, clock)
    admitted = r.admit(payload())
    assert admitted['state'] == 'admitted' and admitted['protocol'] == PROTOCOL and admitted['ok'] is True
    final = r.dial('att-1')
    assert len(phone.originated) == 1
    spec = phone.originated[0]
    assert spec['not_after'] == 2000.0 and spec['call_id'] == admitted['call_id']
    assert spec['target_ref'] == CONFIG.target_ref and spec['account_ref'] == CONFIG.account_ref
    spoken = ' '.join(phone.said)
    assert 'Deploy the fix now?' in spoken and 'да' in spoken and 'нет' in spoken
    assert any('нет' in text and 'подтверд' in text.lower() for text in phone.said[1:])
    receipt = final['receipt']
    assert final['state'] == 'confirmed'
    assert receipt == {
        'protocol': PROTOCOL, 'event': 'question_answer', 'callId': admitted['call_id'],
        'call_id': admitted['call_id'], 'request_id': 'req-1', 'attempt_id': 'att-1',
        'actor': CONFIG.actor, 'value': 'no', 'input_method': 'dtmf', 'method': 'dtmf',
        'readback': True, 'confirmed': True, 'confirmation': True, 'state': 'confirmed'}
    assert r.dial('att-1')['receipt'] == receipt
    assert len(phone.originated) == 1 and phone.hangups == 1


@pytest.mark.parametrize("mode", ["exact", "premature", "wrong_confirmation", "malformed", "core_error"])
def test_selected_question_dialogue_owns_actual_route_prompts_and_receipt(tmp_path, monkeypatch, mode):
    import json
    from universal_userio import question_phone_route as phone_route
    clock = Clock()
    confirmation = YES if mode != "wrong_confirmation" else {"kind":"input","method":"speech","value":"может быть"}
    phone = FakeAsterisk(clock, [{"kind":"input","method":"dtmf","value":"2"}, confirmation])
    seen = []
    def evaluate(raw):
        request = json.loads(raw)
        assert request["operation"] == "question.phone_dialogue"
        value = request["input"]
        assert set(value) == {"question", "choices", "talk", "event"}
        assert value["question"] == "Deploy the fix now?"
        seen.append(value)
        talk = dict(phase="ask",rounds=0,value=None,label=None,method=None,outcome=None,
                    prompts=["Вопрос: fixture"])
        if value["talk"] is not None:
            if value["talk"]["phase"] == "ask":
                assert value["event"]["dtmf_index"] == 2
                talk.update(phase="confirm",value="no",label="нет",method="dtmf",
                            prompts=["Вы выбрали: нет. Подтвердите."])
                if mode == "premature":
                    talk.update(phase="done",outcome="confirmed",prompts=["Ответ принят."])
                if mode == "malformed":
                    talk["rounds"] = True
                if mode == "core_error":
                    raise RuntimeError("synthetic core unavailable")
            else:
                talk.update(phase="done",value="no",label="нет",method="dtmf",outcome="confirmed",
                            prompts=["Ответ принят. До свидания."])
        return json.dumps(dict(version=1,request_id=request["request_id"],ok=True,result=talk),
                          ensure_ascii=False).encode()
    monkeypatch.setattr(phone_route,"configured_read_evaluator",lambda:evaluate,raising=False)
    r = route(tmp_path, phone, clock)
    r.admit(payload())
    final = r.dial("att-1")
    assert seen
    assert len(phone.originated) == 1 and phone.hangups == 1
    if mode == "exact":
        assert final["state"] == "confirmed" and final["receipt"]["value"] == "no"
        assert phone.said == ["Вопрос: fixture", "Вы выбрали: нет. Подтвердите.", "Ответ принят. До свидания."]
    else:
        assert final["state"] == "unknown"
        assert "value" not in final["receipt"]
    assert r.dial("att-1") == final
    assert len(phone.originated) == 1


def test_native_dialogue_matches_legacy_real_route_when_built(tmp_path, monkeypatch):
    import importlib
    import os
    from universal_userio import question_phone_route as phone_route
    if os.environ.get("USERIO_TEST_NATIVE_CORE") != "1":
        pytest.skip("native extension build gate not requested")
    native = importlib.import_module("_userio_core").evaluate
    cases = [
        [{"kind":"input","method":"dtmf","value":"2"}, YES],
        [{"kind":"input","method":"speech","value":"ДА!"},{"kind":"input","method":"speech","value":"Подтверждаю"}],
        [{"kind":"input","method":"dtmf","value":"1"},{"kind":"input","method":"dtmf","value":"2"},
         {"kind":"input","method":"speech","value":"нет"}, YES],
        [{"kind":"silence"}]*3,
        [{"kind":"input","method":"dtmf","value":"0"}],
        [{"kind":"input","method":"dtmf","value":"1"},{"kind":"hangup"}],
        [{"kind":"input","method":"dtmf","value":" 2 "},{"kind":"input","method":"dtmf","value":"02"},YES],
    ]
    for i, events in enumerate(cases):
        outputs = []
        for mode, evaluator in (("legacy",None),("native",native)):
            monkeypatch.setattr(phone_route,"configured_read_evaluator",lambda:evaluator)
            clock=Clock(); phone=FakeAsterisk(clock,events)
            r=route(tmp_path / str(i) / mode,phone,clock)
            r.admit(payload())
            result=r.dial("att-1")
            outputs.append((result["state"],result["receipt"],phone.said,phone.hangups))
        assert outputs[0] == outputs[1]


def test_speech_choice_and_spoken_confirmation(tmp_path):
    clock = Clock()
    phone = FakeAsterisk(clock, [{'kind': 'input', 'method': 'speech', 'value': 'Да.'},
                                 {'kind': 'input', 'method': 'speech', 'value': 'подтверждаю'}])
    r = route(tmp_path, phone, clock)
    r.admit(payload())
    receipt = r.dial('att-1')['receipt']
    assert receipt['value'] == 'yes' and receipt['method'] == 'speech' and receipt['confirmation'] is True


def test_repeat_and_restart_never_dial_twice(tmp_path):  # A2, B1, C1
    clock = Clock(); phone = FakeAsterisk(clock, [YES, YES])
    first = route(tmp_path, phone, clock)
    a = first.admit(payload())
    assert first.admit(payload()) == a
    first.dial('att-1')
    second = route(tmp_path, phone, clock)
    assert second.admit(payload())['call_id'] == a['call_id']
    assert second.dial('att-1')['state'] == 'confirmed'
    second.drain()
    assert len(phone.originated) == 1


def test_crash_between_dial_and_record_reads_unknown_after_restart(tmp_path):  # A9, C1, C2
    clock = Clock(); phone = FakeAsterisk(clock, fail=Crash())
    first = route(tmp_path, phone, clock)
    first.admit(payload())
    with pytest.raises(Crash):
        first.dial('att-1')
    phone.fail = None
    second = route(tmp_path, phone, clock)
    assert second.readback('att-1')['state'] == 'unknown'
    assert second.dial('att-1')['state'] == 'unknown'
    second.drain()
    assert len(phone.originated) == 1


def test_two_processes_dial_once(tmp_path):  # A3, B4, C6
    clock = Clock(); phone = FakeAsterisk(clock, [YES, YES])
    routes = [route(tmp_path, phone, clock) for _ in range(6)]
    routes[0].admit(payload())
    barrier = threading.Barrier(len(routes))
    errors = []

    def run(r):
        barrier.wait()
        try:
            r.dial('att-1')
        except Exception as error:  # surfaced below
            errors.append(error)

    threads = [threading.Thread(target=run, args=(r,)) for r in routes]
    for t in threads: t.start()
    for t in threads: t.join(10)
    assert not errors
    assert len(phone.originated) == 1
    assert routes[0].readback('att-1')['state'] == 'confirmed'


def test_adapter_exception_ends_unknown_and_never_redials(tmp_path):  # B2, C2
    clock = Clock(); phone = FakeAsterisk(clock, fail=TimeoutError('no reply from gateway'))
    r = route(tmp_path, phone, clock)
    r.admit(payload())
    assert r.dial('att-1')['state'] == 'unknown'
    phone.fail = None
    assert r.dial('att-1')['state'] == 'unknown'
    assert route(tmp_path, phone, clock).dial('att-1')['state'] == 'unknown'
    assert len(phone.originated) == 1


def test_unrecognised_provider_result_is_unknown(tmp_path):  # A7
    clock = Clock(); phone = FakeAsterisk(clock, outcome='ringing')
    r = route(tmp_path, phone, clock)
    r.admit(payload())
    assert r.dial('att-1')['state'] == 'unknown'


def test_exception_inside_the_conversation_is_unknown(tmp_path):
    clock = Clock()

    def lost():
        raise OSError('socket lost')

    phone = FakeAsterisk(clock, on_listen=lost)
    r = route(tmp_path, phone, clock)
    r.admit(payload())
    assert r.dial('att-1')['state'] == 'unknown'
    assert len(phone.originated) == 1


@pytest.mark.parametrize('change', ['target_ref', 'account_ref', 'actor', 'store_generation'])
def test_repeat_with_another_binding_conflicts_before_any_effect(tmp_path, change):  # A2
    clock = Clock(); phone = FakeAsterisk(clock)
    route(tmp_path, phone, clock).admit(payload())
    moved = Config(**{**CONFIG.__dict__, change: 'changed-' + change})
    other = payload(store_generation=moved.store_generation, expected_binding={
        'actor_id': moved.actor, 'account_ref': moved.account_ref, 'target_ref': moved.target_ref})
    with pytest.raises(Conflict):
        route(tmp_path, phone, clock, moved).admit(other)
    assert not phone.originated


@pytest.mark.parametrize('field,value', [('not_after', 1999.0), ('question', 'Other?'),
                                         ('choices', ['yes']), ('attempt_id', 'att-2')])
def test_repeat_with_changed_intent_conflicts(tmp_path, field, value):
    clock = Clock(); phone = FakeAsterisk(clock)
    r = route(tmp_path, phone, clock)
    r.admit(payload())
    with pytest.raises(Conflict):
        r.admit(payload(**{field: value}))
    with pytest.raises(Conflict):
        r.admit(payload(request='req-2'))  # same attempt id under another request
    assert not phone.originated


@pytest.mark.parametrize('mutation', ['actor', 'account', 'target', 'generation', 'protocol',
                                      'deadline', 'choices', 'empty-question', 'missing-binding'])
def test_rejected_intent_leaves_no_admission(tmp_path, mutation):  # A1
    clock = Clock(); phone = FakeAsterisk(clock)
    r = route(tmp_path, phone, clock)
    bad = payload()
    binding = bad['expected_binding']
    if mutation == 'actor': binding['actor_id'] = 'someone-else'
    elif mutation == 'account': binding['account_ref'] = 'phone:other'
    elif mutation == 'target': binding['target_ref'] = 'agentcall.other'
    elif mutation == 'generation': bad['store_generation'] = 'gen-0'
    elif mutation == 'protocol': bad['protocol'] = 'noticeplace.question.v0'
    elif mutation == 'deadline': bad['not_after'] = True
    elif mutation == 'choices': bad['choices'] = [str(i) for i in range(10)]
    elif mutation == 'empty-question': bad['question'] = ' '
    else: bad.pop('expected_binding')
    with pytest.raises((Refused, PermissionError)):
        r.admit(bad)
    assert r.readback('att-1')['state'] == 'never_admitted'
    assert not phone.originated


def test_confirmed_receipt_is_unchangeable(tmp_path):
    clock = Clock(); phone = FakeAsterisk(clock, [YES, YES])
    r = route(tmp_path, phone, clock)
    r.admit(payload())
    receipt = r.dial('att-1')['receipt']
    assert r.store.finish('att-1', 'no_answer', None, 'late_event') is False
    with pytest.raises(sqlite3.DatabaseError):
        with sqlite3.connect(tmp_path / 'question-calls.sqlite') as db:
            db.execute("UPDATE question_calls SET status='no_answer', receipt=NULL")
    assert r.readback('att-1')['receipt'] == receipt


def test_nothing_dials_after_not_after_also_from_the_queue(tmp_path):
    clock = Clock()

    def slow_call():
        clock.now += 400

    phone = FakeAsterisk(clock, [YES, YES], on_listen=slow_call)
    r = route(tmp_path, phone, clock)
    r.admit(payload())
    r.admit(payload('req-2', 'att-2', not_after=1500.0))
    r.drain()
    assert [s['attempt_id'] for s in phone.originated] == ['att-1']
    late = r.readback('att-2')
    assert late['state'] == 'not_dialled' and late['reason'] == 'not_after_passed'
    assert late['status'] == 'never_admitted'
    clock.now = 3000.0
    r.admit(payload('req-3', 'att-3', not_after=3000.0))
    assert r.dial('att-3')['state'] == 'not_dialled'
    assert len(phone.originated) == 1


def test_answer_without_confirmation_is_no_answer(tmp_path):
    clock = Clock()
    phone = FakeAsterisk(clock, [YES, {'kind': 'silence'}, {'kind': 'silence'}, {'kind': 'silence'}])
    r = route(tmp_path, phone, clock)
    r.admit(payload())
    final = r.dial('att-1')
    assert final['state'] == 'no_answer'
    assert final['receipt']['event'] == 'no_answer' and 'value' not in final['receipt']


def test_hangup_after_choice_is_no_answer(tmp_path):
    clock = Clock(); phone = FakeAsterisk(clock, [YES])
    r = route(tmp_path, phone, clock)
    r.admit(payload())
    assert r.dial('att-1')['state'] == 'no_answer'


def test_no_pickup_refusal_and_declined_question_are_distinct(tmp_path):
    clock = Clock()
    cases = {'no_answer': FakeAsterisk(clock, outcome='no_answer'),
             'refused': FakeAsterisk(clock, outcome='refused'),
             'declined': FakeAsterisk(clock, [{'kind': 'input', 'method': 'dtmf', 'value': '0'}])}
    states = {}
    for name, phone in cases.items():
        r = route(tmp_path / name, phone, clock)
        r.admit(payload())
        states[name] = r.dial('att-1')['state']
    assert states == {'no_answer': 'no_answer', 'refused': 'refused', 'declined': 'refused'}


def test_generation_change_after_admission_never_dials(tmp_path):
    clock = Clock(); phone = FakeAsterisk(clock)
    route(tmp_path, phone, clock).admit(payload())
    moved = Config(**{**CONFIG.__dict__, 'store_generation': 'gen-2'})
    final = route(tmp_path, phone, clock, moved).dial('att-1')
    assert final['state'] == 'not_dialled' and final['reason'] == 'store_generation_changed'
    assert not phone.originated


def test_readback_is_query_only(tmp_path):
    clock = Clock(); phone = FakeAsterisk(clock)
    r = route(tmp_path, phone, clock)
    assert r.readback('att-x') == {'protocol': PROTOCOL, 'attempt_id': 'att-x',
                                   'status': 'never_admitted', 'state': 'never_admitted'}
    a = r.admit(payload())
    seen = r.readback('att-1')
    assert seen['call_id'] == a['call_id'] and seen['status'] == 'sent' and seen['state'] == 'admitted'
    assert seen['request_id'] == 'req-1'
    assert not phone.originated


def test_disabled_or_unwired_route_fails_closed(tmp_path):
    clock = Clock()
    off = route(tmp_path, FakeAsterisk(clock), clock, Config(**{**CONFIG.__dict__, 'enabled': False}))
    with pytest.raises(Refused):
        off.admit(payload())
    assert off.readiness() == {'ready': False, 'dial_deadline': False, 'confirmed_answer': False,
                               'reason': 'userio_missing_dial_deadline_and_confirmed_answer'}
    unwired = route(tmp_path / 'unwired', None, clock)
    assert unwired.readiness()['ready'] is False
    with pytest.raises(Refused):
        unwired.admit(payload())
    assert route(tmp_path, FakeAsterisk(clock), clock).readiness() == {
        'ready': True, 'dial_deadline': True, 'confirmed_answer': True, 'protocol': PROTOCOL}
