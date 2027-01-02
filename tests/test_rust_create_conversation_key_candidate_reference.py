import ast
from pathlib import Path
from types import SimpleNamespace

LEGACY = Path(__file__).resolve().parents[1] / "src/universal_userio/store.py"


def key_prelude(source, sender, account="", peer="", found=None):
    fn = next(n for n in ast.walk(ast.parse(LEGACY.read_text()))
              if isinstance(n, ast.FunctionDef) and n.name == "create_conversation")
    start = next(i for i, n in enumerate(fn.body) if isinstance(n, ast.Assign)
                 and isinstance(n.targets[0], ast.Tuple))
    end = next(i for i, n in enumerate(fn.body[start:], start) if isinstance(n, ast.Assign)
               and isinstance(n.targets[0], ast.Name) and n.targets[0].id == "conversation_id")
    calls = []

    def lookup(key, *, user_id):
        assert user_id == "fictional-owner"
        calls.append(key)
        return found

    ns = {"self": SimpleNamespace(conversation_id_for_key=lookup),
          "user_id": "fictional-owner", "source": source, "sender": sender,
          "account_ref": account, "peer_id": peer}
    # Stop before the legacy hash/insert/update or any other effect.
    exec(compile(ast.Module(body=fn.body[start:end+1], type_ignores=[]), str(LEGACY), "exec"), ns)
    assert calls == [ns["message_key"]]
    return ns["message_key"], ns["conversation_id"]


def test_dashboard_telegram_any_nonempty_peer_and_raw_account_peer():
    assert key_prelude("telegram", "Sender", "telegram:fictional", "non-numeric-peer") == (
        "telegram:telegram:fictional:non-numeric-peer", None)
    assert key_prelude("telegram", "Sender", " telegram:fictional ", " peer ") == (
        "telegram: telegram:fictional : peer ", None)
    for account, peer in [("", "non-numeric-peer"), ("telegram:fictional", "")]:
        assert key_prelude("telegram", "Sender", account, peer) == ("telegram:Sender", None)


def test_mail_aliases_without_general_peer_key_rules():
    for source in ["mail", "email", "gmail", "gmail:fictional"]:
        assert key_prelude(" " + source + " ", " Fictional-Marker ", "unused", "unused") == (
            "email:fictional-marker", None)
    for source in ["email:fictional", "MAIL", "max"]:
        assert key_prelude(source, "Fictional-Marker", "unused", "unused") == (
            source + ":Fictional-Marker", None)


def test_existing_lookup_and_required_source_sender():
    assert key_prelude("local", "Sender", found="fictional-existing") == ("local:Sender", "fictional-existing")
    for source, sender in [("", "Sender"), ("local", ""), ("  ", "Sender"), ("local", "  ")]:
        try:
            key_prelude(source, sender)
        except ValueError as exc:
            assert str(exc) == "source and sender are required"
        else:
            raise AssertionError("missing source/sender must refuse")
