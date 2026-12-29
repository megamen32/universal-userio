"""Optional formatting of a prepared draft: neutral styled spans over its exact text.

A span is ``{type: bold|italic|link|quote, offset, length, url?}``; offsets and lengths
count UTF-16 units of the stored body, the unit messengers use. Formatting is additive:
a consumer that sends no spans gets the old plain-text draft, a connector that cannot
show them sends the same plain text, and one broken span drops all of them. Formatting
never fails a send. Spans are stored once per draft and stay immutable, like its body.
"""
from __future__ import annotations

import json
import re

from .rust_core_binding import CoreBindingError, evaluate_result

TYPES = ('bold', 'italic', 'link', 'quote')
MAX_SPANS = 100
_KEYS = {'type', 'offset', 'length', 'url'}
_URL = re.compile(r'https?://\S{1,2048}')
_SCHEMA = """CREATE TABLE IF NOT EXISTS draft_formatting (
    user_id TEXT NOT NULL, draft_id TEXT NOT NULL, entities TEXT NOT NULL,
    PRIMARY KEY(user_id, draft_id))"""


def _units(text: str) -> int:
    return len(text.encode('utf-16-le')) // 2


def _edges(text: str) -> set[int]:
    edges, at = {0}, 0
    for char in text:
        at += 2 if ord(char) > 0xFFFF else 1
        edges.add(at)
    return edges


def _span(item, edges: set[int], shift: int):
    if not isinstance(item, dict) or set(item) - _KEYS or item.get('type') not in TYPES:
        return None
    offset, length = item.get('offset'), item.get('length')
    if type(offset) is not int or type(length) is not int:
        return None
    offset -= shift
    if offset < 0 or length <= 0 or offset not in edges or offset + length not in edges:
        return None
    span = {'type': item['type'], 'offset': offset, 'length': length}
    if item['type'] == 'link':
        url = item.get('url')
        if not isinstance(url, str) or not _URL.fullmatch(url):
            return None
        span['url'] = url
    return span


def _native_entities(text: str, entities, shift: int) -> list[dict]:
    # Transport only exact JSON lexemes. Python's unbounded integers and the
    # stripped-prefix adjustment stay here; invalid styles are simply absent.
    if not isinstance(entities, list) or not entities or len(entities) > MAX_SPANS:
        return []
    maximum = 2 * len(text)
    wire = []
    for item in entities:
        if not isinstance(item, dict) or set(item) - _KEYS:
            return []
        offset, length = item.get('offset'), item.get('length')
        if type(offset) is not int or type(length) is not int:
            return []
        offset -= shift
        if not 0 <= offset <= maximum or not 0 < length <= maximum:
            return []
        kind = item.get('type')
        span = {'type': kind, 'offset': offset, 'length': length}
        if kind == 'link':
            span['url'] = item.get('url')
        wire.append(span)
    return wire


def normalize(text: str, entities, *, shift: int = 0, evaluator=None) -> list[dict]:
    """Valid spans over ``text`` sorted by offset, or an empty list if any is broken."""
    if evaluator is not None:
        wire = _native_entities(text, entities, shift)
        if not wire:
            return []
        try:
            result = evaluate_result(evaluator, "draft.normalize_spans", {"text": text, "entities": wire})
        except CoreBindingError:
            return []  # Formatting is optional, even if the selected core fails.
        if (type(result) is dict and set(result) == {"spans"} and type(result["spans"]) is list
                and all(type(span) is dict for span in result["spans"])):
            return result["spans"]
        return []
    # REMOVE_AFTER 2027-03-31: duplicate Python span normalization, after native parity and cutover.
    if not isinstance(entities, list) or not entities or len(entities) > MAX_SPANS:
        return []
    edges = _edges(text)
    spans = [_span(item, edges, shift) for item in entities]
    if any(span is None for span in spans):
        return []
    return sorted(spans, key=lambda span: (span['offset'], -span['length']))


def for_body(raw_text, body: str, entities, *, evaluator=None) -> list[dict]:
    """Spans of the submitted text, moved onto the body that UserIO stores stripped."""
    raw = str(raw_text or '')
    return normalize(body, entities, shift=_units(raw[:len(raw) - len(raw.lstrip())]), evaluator=evaluator)


def save(store, draft_id: str, spans: list[dict], *, user_id=None) -> None:
    """Keep the first spans of a draft: a repeated prepare never changes them."""
    if not spans:
        return
    with store._lock, store._connection:
        store._connection.execute(_SCHEMA)
        store._connection.execute(
            'INSERT OR IGNORE INTO draft_formatting(user_id,draft_id,entities) VALUES(?,?,?)',
            (store._user(user_id), draft_id, json.dumps(spans, ensure_ascii=False)))


def load(store, draft_id: str, *, user_id=None) -> list[dict]:
    if not store._table_exists('draft_formatting'):
        return []
    with store._lock:
        row = store._connection.execute(
            'SELECT entities FROM draft_formatting WHERE user_id=? AND draft_id=?',
            (store._user(user_id), draft_id)).fetchone()
    return json.loads(row[0]) if row else []
