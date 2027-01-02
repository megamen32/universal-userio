"""Exact legacy token text shape on fictional strings, no file open/read."""
import ast
import json
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
FIXTURE = ROOT / "rust/userio-read-store/tests/fixtures/configured_telegram_registry_token.json"

def reference():
    tree=ast.parse((ROOT/"src/universal_userio/connector_contract.py").read_text())
    cls=next(n for n in tree.body if isinstance(n,ast.ClassDef) and n.name=="HttpConnector")
    request=next(n for n in cls.body if isinstance(n,ast.FunctionDef) and n.name=="_request")
    check=next(n for n in request.body if isinstance(n,ast.If) and any(
        isinstance(c,ast.Attribute) and c.attr=="isspace" for c in ast.walk(n)))
    class ConnectorError(Exception): pass
    code=compile(ast.Module(body=[check],type_ignores=[]),"<legacy token shape>","exec")
    cases=[]
    for raw in (""," ","fictional-token","  fictional-token  ","\nfictional-token\r\n",
                "\u001cfictional-token\u001f","fictional token","fictional\ttext",
                "fictional\ntext"," fictional-ю ","\u00a0fictional\u00a0","\u2003"):
        # Exact .read_text().strip() semantics, applied solely to literal fixture.
        token=raw.strip()
        try: exec(code,dict(token=token,ConnectorError=ConnectorError))
        except ConnectorError: cases.append(dict(raw=raw,valid=False))
        else: cases.append(dict(raw=raw,valid=True,trimmed=token))
    return cases

def test_exact_legacy_token_text_shape_reference():
    assert reference()==json.loads(FIXTURE.read_text())
