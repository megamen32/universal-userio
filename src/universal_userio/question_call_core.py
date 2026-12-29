"""Pure rules for owner question calls (noticeplace.question.v1).

No I/O here: parsing a versioned admission, the stable call identity, the
spoken question/readback/confirmation dialogue and the bound receipt. The
store and the Asterisk adapter live in question_phone_route.py.
"""
from __future__ import annotations

from dataclasses import dataclass, field, replace
from datetime import datetime
import hashlib
import json
import math
import re
import unicodedata
import uuid
from zoneinfo import ZoneInfo

from .noticeplace_calls import _require_expected_binding, _text

PROTOCOL = 'noticeplace.question.v1'
NOT_READY = 'userio_missing_dial_deadline_and_confirmed_answer'
TERMINAL = ('confirmed', 'no_answer', 'refused', 'unknown', 'not_dialled')
MAX_CHOICES = 9  # one DTMF digit each; 0 declines
MAX_ROUNDS = 3
_ID = re.compile(r'[A-Za-z0-9][A-Za-z0-9:._-]{0,127}')
_YES = frozenset({'да', 'подтверждаю', 'верно', 'правильно', 'yes', 'confirm'})
_NO = frozenset({'нет', 'неверно', 'заново', 'no'})
_DECLINE = frozenset({'отказ', 'отказываюсь', 'не буду отвечать', 'decline'})


class Refused(ValueError):
    """Pre-effect refusal: nothing is stored and nothing dials."""


class Conflict(ValueError):
    """The request or attempt id is already bound to a different intent."""


@dataclass(frozen=True)
class Config:
    enabled: bool
    account_ref: str
    target_ref: str
    actor: str
    store_generation: str
    allowed_hours: tuple = (0, 1440)
    timezone: str = 'UTC'


@dataclass(frozen=True)
class Intent:
    request_id: str
    attempt_id: str
    account_ref: str
    target_ref: str
    actor: str
    store_generation: str
    not_after: float
    question: str
    choices: tuple  # ((value, label), ...)


def config_from_env(env) -> Config:
    get = lambda key: str(env.get('USERIO_QUESTION_PHONE_' + key, '')).strip()
    return Config(enabled=get('ENABLED') == '1', account_ref=get('ACCOUNT'), target_ref=get('TARGET_REF'),
                  actor=get('ACTOR'), store_generation=get('STORE_GENERATION'),
                  allowed_hours=_parse_hours(get('ALLOWED_HOURS')), timezone=get('TIMEZONE') or 'UTC')


def _parse_hours(value):
    match = re.fullmatch(r'(\d{2}):(\d{2})-(\d{2}):(\d{2})', value)
    if not match:
        return ()
    start_hour, start_minute, end_hour, end_minute = (int(part) for part in match.groups())
    if start_hour > 23 or end_hour > 24 or start_minute > 59 or end_minute > 59 or end_hour == 24 and end_minute:
        return ()
    return start_hour * 60 + start_minute, end_hour * 60 + end_minute


def config_ready(config: Config) -> bool:
    try:
        ZoneInfo(config.timezone)
    except (KeyError, TypeError):
        return False
    return (config.enabled and all((config.account_ref, config.target_ref, config.actor, config.store_generation))
            and isinstance(config.allowed_hours, tuple) and len(config.allowed_hours) == 2)


def within_allowed_hours(config: Config, now: float) -> bool:
    """Apply Notice Place's pinned contact window before any dial effect."""
    local = datetime.fromtimestamp(now, ZoneInfo(config.timezone))
    minute = local.hour * 60 + local.minute
    start, end = config.allowed_hours
    return start <= minute < end if start < end else minute >= start or minute < end


def _identifier(value, name):
    if not isinstance(value, str) or not _ID.fullmatch(value):
        raise Refused('invalid ' + name)
    return value


def _choices(value):
    if not isinstance(value, list) or not 1 <= len(value) <= MAX_CHOICES:
        raise Refused('invalid choices')
    items = [(item, item) if isinstance(item, str) else
             (item.get('value'), item.get('label') or item.get('value')) if isinstance(item, dict) else (None, None)
             for item in value]
    if any(not isinstance(v, str) or not v.strip() or len(v) > 500 or not isinstance(l, str) for v, l in items):
        raise Refused('invalid choices')
    items = tuple((v, _text(l, 120)) for v, l in items)
    if len({v for v, _ in items}) != len(items) or len({normalise(l) for _, l in items}) != len(items):
        raise Refused('ambiguous choices')
    return items


def parse_intent(payload, config: Config) -> Intent:
    """Validate a v1 admission against the pinned route; raise before any effect."""
    if not config_ready(config):
        raise Refused('question_phone_disabled')
    if not isinstance(payload, dict) or payload.get('protocol') != PROTOCOL:
        raise Refused('unsupported protocol')
    _require_expected_binding(payload, config.actor,
                              {'account_ref': config.account_ref, 'target_ref': config.target_ref})
    if payload.get('store_generation') != config.store_generation:
        raise Refused('store generation mismatch')
    not_after = payload.get('not_after')
    if type(not_after) not in (int, float) or not math.isfinite(not_after) or not_after <= 0:
        raise Refused('invalid not_after')
    question = payload.get('question')
    if not isinstance(question, str) or not question.strip() or len(question) > 2000:
        raise Refused('invalid question')
    return Intent(request_id=_identifier(payload.get('request_id'), 'request_id'),
                  attempt_id=_identifier(payload.get('attempt_id'), 'attempt_id'),
                  account_ref=config.account_ref, target_ref=config.target_ref, actor=config.actor,
                  store_generation=config.store_generation, not_after=float(not_after),
                  question=_text(question, 600), choices=_choices(payload.get('choices')))


def digest(intent: Intent) -> str:
    """Everything a repeat must match: binding, generation, deadline and words."""
    body = json.dumps([intent.request_id, intent.attempt_id, intent.account_ref, intent.target_ref,
                       intent.actor, intent.store_generation, intent.not_after, intent.question,
                       [list(c) for c in intent.choices]], ensure_ascii=False)
    return hashlib.sha256(body.encode()).hexdigest()


def call_id_for(intent: Intent) -> str:
    return str(uuid.uuid5(uuid.NAMESPACE_URL, 'userio:question-phone\0' + digest(intent)))


def normalise(text) -> str:
    text = unicodedata.normalize('NFKC', str(text)).casefold().replace('ё', 'е')
    return ' '.join(re.sub(r'[^\w\s]', ' ', text).split())


# Dialogue: a pure step function over immutable state.

@dataclass(frozen=True)
class Talk:
    phase: str = 'ask'          # ask -> confirm -> done
    rounds: int = 0
    value: str | None = None
    label: str | None = None
    method: str | None = None
    outcome: str | None = None  # confirmed | no_answer | refused
    prompts: tuple = field(default=())


def _ask_prompt(intent: Intent) -> str:
    options = '; '.join(f'{label} — нажмите {i}' for i, (_, label) in enumerate(intent.choices, 1))
    return (f'Вопрос: {intent.question} Варианты: {options}. Можно сказать вариант голосом. '
            'Чтобы отказаться отвечать, нажмите 0.')


def _readback_prompt(label: str) -> str:
    return (f'Вы выбрали: {label}. Если верно, подтвердите: нажмите 1 или скажите «подтверждаю». '
            'Чтобы выбрать заново, нажмите 2 или скажите «нет».')


def opening(intent: Intent) -> Talk:
    return Talk(prompts=(_ask_prompt(intent),))


def _match(intent: Intent, method, value):
    if method == 'dtmf':
        if value.isdigit() and 1 <= int(value) <= len(intent.choices):
            return intent.choices[int(value) - 1]
        return None
    said = normalise(value)
    found = [c for c in intent.choices if said in {normalise(c[0]), normalise(c[1])}]
    return found[0] if len(found) == 1 else None


def _again(talk: Talk, prompt: str) -> Talk:
    if talk.rounds + 1 >= MAX_ROUNDS:
        return replace(talk, phase='done', outcome='no_answer', prompts=())
    return replace(talk, rounds=talk.rounds + 1, prompts=(prompt,))


def step(intent: Intent, talk: Talk, event) -> Talk:
    """Advance one heard event; unconfirmed or unclear input never becomes an answer."""
    if talk.phase == 'done':
        return talk
    kind = event.get('kind') if isinstance(event, dict) else None
    if kind not in {'input', 'silence'}:
        return replace(talk, phase='done', outcome='no_answer', prompts=())
    method, value = event.get('method'), event.get('value')
    heard = kind == 'input' and method in {'dtmf', 'speech'} and isinstance(value, str) and value.strip()
    said = normalise(value) if heard else ''
    if heard and (said in _DECLINE or method == 'dtmf' and said == '0'):
        return replace(talk, phase='done', outcome='refused', prompts=())
    if talk.phase == 'ask':
        choice = _match(intent, method, value) if heard else None
        if choice is None:
            return _again(talk, _ask_prompt(intent))
        return replace(talk, phase='confirm', value=choice[0], label=choice[1], method=method,
                       prompts=(_readback_prompt(choice[1]),))
    if heard and (said in _YES or method == 'dtmf' and said == '1'):
        return replace(talk, phase='done', outcome='confirmed', prompts=('Ответ принят. До свидания.',))
    if heard and (said in _NO or method == 'dtmf' and said == '2'):
        return _again(replace(talk, phase='ask', value=None, label=None, method=None), _ask_prompt(intent))
    return _again(talk, _readback_prompt(talk.label))


# Receipts and readback projection.

_EVENT = {'confirmed': 'question_answer', 'no_answer': 'no_answer', 'refused': 'ended',
          'unknown': 'error', 'not_dialled': 'ended'}


def receipt_for(intent: Intent, call_id: str, state: str, talk: Talk | None = None) -> dict:
    """Bound terminal receipt; only a confirmed one carries a value."""
    receipt = {'protocol': PROTOCOL, 'event': _EVENT[state], 'callId': call_id, 'call_id': call_id,
               'request_id': intent.request_id, 'attempt_id': intent.attempt_id, 'actor': intent.actor}
    if state == 'confirmed':
        receipt.update(value=talk.value, input_method=talk.method, method=talk.method,
                       readback=True, confirmed=True, confirmation=True)
    return {**receipt, 'state': state}


def readback_view(row, *, owned: bool) -> dict:
    """Project a stored row; a dial claim this process does not own reads unknown."""
    if row is None:
        return None
    state = row['status']
    if state in {'dialling', 'in_call'} and not owned:
        state = 'unknown'
    view = {'protocol': PROTOCOL, 'attempt_id': row['attempt_id'], 'request_id': row['request_id'],
            'call_id': row['call_id'], 'state': state,
            'status': 'never_admitted' if state == 'not_dialled' else 'sent',
            'not_after': row['not_after']}
    if row['reason']:
        view['reason'] = row['reason']
    if row['receipt']:
        view['receipt'] = json.loads(row['receipt'])
    return view


def never_admitted(attempt_id: str) -> dict:
    return {'protocol': PROTOCOL, 'attempt_id': attempt_id, 'status': 'never_admitted', 'state': 'never_admitted'}
