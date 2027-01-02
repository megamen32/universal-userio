"""Execute exact legacy body and present transcript relation on fictional text."""
import ast
import json
import re
from collections.abc import Mapping
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
FIXTURE = ROOT / "rust/userio-core/tests/fixtures/inbox_content_normalization.json"


def legacy():
    tree = ast.parse((ROOT / "src/universal_userio/adapters.py").read_text())
    fn = next(n for n in tree.body if isinstance(n, ast.FunctionDef)
              and n.name == "inbox_message_from_envelope")
    prefix = []
    for node in fn.body:
        if isinstance(node, ast.Assign) and isinstance(node.targets[0], ast.Name) and node.targets[0].id == "body":
            prefix.append(node)
        if isinstance(node, ast.If) and any(isinstance(n, ast.Assign)
                and isinstance(n.targets[0], ast.Name) and n.targets[0].id == "body"
                for n in node.body):
            prefix.append(node)
    start = next(i for i, n in enumerate(fn.body) if isinstance(n, ast.Assign)
                 and isinstance(n.targets[0], ast.Name) and n.targets[0].id == "raw_attachments")
    stop = next(i for i, n in enumerate(fn.body) if isinstance(n, ast.Return))
    code = compile(ast.Module(body=prefix+fn.body[start:stop], type_ignores=[]),
                   "<legacy body relation>", "exec")
    def evaluate(source, body, attachments):
        scope = {"source":source, "payload":{"body":body,"attachments":attachments},
                 "Mapping":Mapping,"Any":object,"re":re}
        exec(code, scope)
        return scope["body"]
    return evaluate


def reference():
    evaluate = legacy()
    voice = [{"kind":"voice","transcript":"fictional words"}]
    cases = []
    variants = [
        (None, []), ("  text  ", []), ("  text  ", voice), ("", voice),
        ("[audio]",voice), ("[ VoIcE ]",voice), ("[ Telegram audio ]",voice),
        ("[WhatsApp голосовое]",voice), ("[WhatſApp audıo]",voice),
        ("[\u001caudio\u001f]",voice), (" [voice] ",voice),
        ("[telegramvoice]",voice), ("[audio extra]",voice),
        ("fictional",voice), ("caption\n\nfictional",voice),
        ("caption\n\n",voice), ("contains fictional words already",voice),
        ("fictional words",voice), ("caption\n\nfictional words already",voice),
        ("text",[{"kind":"image","transcript":"fictional words"}]),
        ("text",[{"kind":"VOICE","transcript":" first "},{"kind":"audio","transcript":"first"},
                 {"kind":"voice","transcript":" second "},{"kind":"audio","transcript":""}]),
        ("text",[{"kind":" voice","transcript":"fictional words"}]),
        (False,voice), (42,voice), ("[аудио]",[{"kind":"audio","transcript":7}]),
        ("text",[None,{"kind":"audio","transcript":None},42]),
    ]
    for source in ("telegram","max","sms","matrix","whatsapp","email:fictional"):
        for body, attachments in variants:
            cases.append(dict(source=source,body=body,attachments=attachments,
                              expected=evaluate(source,body,attachments)))
    return cases


def test_exact_legacy_inbox_content_reference():
    assert reference() == json.loads(FIXTURE.read_text())


def test_legacy_conditional_codepoint_cap():
    evaluate = legacy()
    transcript = "🦊"*65_540
    voice = [{"kind":"voice","transcript":transcript}]
    assert evaluate("telegram","[voice]",voice) == "🦊"*65_536
    assert evaluate("telegram",transcript,[]) == transcript
    already = "before"+transcript+"after"
    assert evaluate("telegram",already,voice) == already
