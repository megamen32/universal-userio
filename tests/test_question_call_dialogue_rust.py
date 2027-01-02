"""Frozen pure dialogue reference for a later Rust port; no route, store or provider."""
from dataclasses import asdict, replace

import pytest

from universal_userio.question_call_core import Intent, opening, receipt_for, step


INTENT = Intent(
    request_id="fixture-request", attempt_id="fixture-attempt",
    account_ref="fixture-account", target_ref="fixture-target",
    actor="fixture-actor", store_generation="fixture-generation",
    not_after=100, question="Выберите море",
    choices=(("blue", "Синее"), ("green", "Зелёное")),
)
ASK = ("Вопрос: Выберите море Варианты: Синее — нажмите 1; Зелёное — нажмите 2. "
       "Можно сказать вариант голосом. Чтобы отказаться отвечать, нажмите 0.")


def confirm_prompt(label):
    return (f"Вы выбрали: {label}. Если верно, подтвердите: нажмите 1 или скажите «подтверждаю». "
            "Чтобы выбрать заново, нажмите 2 или скажите «нет».")


def view(phase="ask", rounds=0, value=None, label=None, method=None, outcome=None, prompts=()):
    # JSON-compatible state projection; the existing dataclass holds prompts as a tuple.
    return dict(phase=phase, rounds=rounds, value=value, label=label, method=method,
                outcome=outcome, prompts=list(prompts))


def state(talk):
    return {**asdict(talk), "prompts": list(talk.prompts)}


def heard(method, value):
    return {"kind": "input", "method": method, "value": value}


def choice(value="blue", label="Синее", method="dtmf", rounds=0):
    return view("confirm", rounds, value, label, method, prompts=(confirm_prompt(label),))


ASK0 = view(prompts=(ASK,))
ASK1 = view(rounds=1, prompts=(ASK,))
ASK2 = view(rounds=2, prompts=(ASK,))
BYE = "Ответ принят. До свидания."
BLUE_CONFIRMED = view("done", 0, "blue", "Синее", "dtmf", "confirmed", (BYE,))
CASES = [
    ("dtmf-confirm", [heard("dtmf", "1"), heard("dtmf", "1")],
     [choice(), BLUE_CONFIRMED]),
    ("unicode-speech", [heard("speech", "  ЗЕЛЁНОЕ!!! "), heard("speech", "ПОДТВЕРЖДАЮ")],
     [choice("green", "Зелёное", "speech"),
      view("done", 0, "green", "Зелёное", "speech", "confirmed", (BYE,))]),
    ("nfkc-alias", [heard("speech", "ＢＬＵＥ"), heard("speech", "yes")],
     [choice(method="speech"), view("done", 0, "blue", "Синее", "speech", "confirmed", (BYE,))]),
    ("unicode-decimal-dtmf", [heard("dtmf", "٢"), heard("dtmf", "1")],
     [choice("green", "Зелёное"), view("done", 0, "green", "Зелёное", "dtmf", "confirmed", (BYE,))]),
    ("decline-before-choice", [heard("dtmf", "0")], [view("done", outcome="refused")]),
    ("decline-after-choice", [heard("dtmf", "1"), heard("speech", "отказ")],
     [choice(), view("done", 0, "blue", "Синее", "dtmf", "refused")]),
    ("reject-and-reselect", [heard("dtmf", "1"), heard("dtmf", "2"), heard("dtmf", "2"),
                             heard("speech", "да")],
     [choice(), ASK1, choice("green", "Зелёное", rounds=1),
      view("done", 1, "green", "Зелёное", "dtmf", "confirmed", (BYE,))]),
    ("no-partial-speech", [heard("speech", "син"), heard("speech", "синее море"),
                           heard("speech", "ничего")],
     [ASK1, ASK2, view("done", 2, outcome="no_answer")]),
    ("silence-exhausts-rounds", [{"kind": "silence"}] * 3,
     [ASK1, ASK2, view("done", 2, outcome="no_answer")]),
    ("unconfirmed-exhausts-rounds", [heard("dtmf", "1")] + [{"kind": "silence"}] * 3,
     [choice(), choice(rounds=1), choice(rounds=2),
      view("done", 2, "blue", "Синее", "dtmf", "no_answer")]),
    ("hangup-after-choice", [heard("dtmf", "1"), {"kind": "hangup"}],
     [choice(), view("done", 0, "blue", "Синее", "dtmf", "no_answer")]),
    ("malformed-event", [None], [view("done", outcome="no_answer")]),
    ("malformed-input", [heard("dtmf", 1), heard("unknown-method", "1"), heard("dtmf", "9")],
     [ASK1, ASK2, view("done", 2, outcome="no_answer")]),
    ("terminal-state-immutable", [heard("dtmf", "1"), heard("dtmf", "1"), heard("dtmf", "0")],
     [choice(), BLUE_CONFIRMED, BLUE_CONFIRMED]),
]


@pytest.mark.parametrize("name,events,expected", CASES, ids=[case[0] for case in CASES])
def test_future_rust_dialogue_contract(name, events, expected):
    talk = opening(INTENT)
    assert state(talk) == ASK0
    for event, expected_state in zip(events, expected, strict=True):
        talk = step(INTENT, talk, event)
        assert state(talk) == expected_state


def test_cross_choice_alias_is_ambiguous():
    # A value and another choice's label may normalize alike, even though
    # individual values and individual labels are all distinct.
    intent = replace(INTENT, choices=(("blue", "Синее"), ("green", "blue")))
    talk = step(intent, opening(intent), heard("speech", "BLUE"))
    assert (talk.phase, talk.rounds, talk.value, talk.method) == ("ask", 1, None, None)


@pytest.mark.parametrize("status,event", [
    ("confirmed", "question_answer"), ("no_answer", "no_answer"), ("refused", "ended"),
    ("unknown", "error"), ("not_dialled", "ended"),
])
def test_future_rust_receipt_contract(status, event):
    talk = step(INTENT, opening(INTENT), heard("dtmf", "1"))
    talk = step(INTENT, talk, heard("dtmf", "1"))
    expected = dict(protocol="noticeplace.question.v1", event=event,
                    callId="fixture-call", call_id="fixture-call",
                    request_id="fixture-request", attempt_id="fixture-attempt",
                    actor="fixture-actor", state=status)
    if status == "confirmed":
        expected.update(value="blue", input_method="dtmf", method="dtmf",
                        readback=True, confirmed=True, confirmation=True)
    assert receipt_for(INTENT, "fixture-call", status, talk) == expected
