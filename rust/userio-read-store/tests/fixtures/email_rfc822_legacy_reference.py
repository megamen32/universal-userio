"""Verify fictional fixture rows against the actual legacy parser, without adapters."""
import ast
import json
import re
import subprocess
from datetime import datetime
from email import message_from_bytes
from email.utils import getaddresses, parseaddr, parsedate_to_datetime
from pathlib import Path
from typing import Any


def main():
    fixtures_dir = Path(__file__).resolve().parent
    repo = fixtures_dir.parents[3]
    legacy = repo / "src/universal_userio/channels/email.py"
    source = (legacy.read_text(encoding="utf-8") if legacy.exists() else
              subprocess.check_output(["git", "show", "HEAD:src/universal_userio/channels/email.py"],
                                      cwd=repo, text=True))
    tree = ast.parse(source)
    wanted = {"_single_message_id", "_parse_email_message"}
    functions = [
        node for node in tree.body
        if isinstance(node, ast.FunctionDef) and node.name in wanted
    ]
    assert {node.name for node in functions} == wanted
    namespace = dict(globals())
    exec(compile(ast.Module(body=functions, type_ignores=[]), str(legacy), "exec"), namespace)
    fixtures = json.loads((fixtures_dir / "email_rfc822_v1.json").read_text(encoding="utf-8"))
    for fixture in fixtures:
        row = namespace["_parse_email_message"](
            fixture["expected"]["uid"], fixture["raw"].encode("ascii")
        )
        actual = {
            "uid": row["uid"],
            "sender": row["sender"],
            "body": row["body"],
            "message_id": row["message_id"],
            "reply_to_message_id": row["in_reply_to"],
            "date": row["date"].isoformat() if row["date"] is not None else None,
            "attachments": [
                {"filename": filename, "media_type": mime}
                for filename, mime, _ in row["attachments"]
            ],
        }
        assert actual == fixture["expected"], fixture["name"]
    print(f"{len(fixtures)} fictional email fixtures matched the legacy parser")


if __name__ == "__main__":
    main()
