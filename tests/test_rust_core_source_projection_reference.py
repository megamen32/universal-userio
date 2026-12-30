"""Reference contract for the shared author/source core projection."""
import json
from pathlib import Path
from universal_userio.source_projection import canonical_author, canonical_source


def test_source_projection_reference():
    path = Path(__file__).resolve().parents[1] / "rust/userio-core/tests/fixtures/source_projection_v1.json"
    cases = json.loads(path.read_text(encoding="utf-8"))
    string_keys = ("author_id", "author_name", "author_username", "author_first_name",
                   "author_last_name", "reply_to_message_id", "reply_to_msg_id",
                   "reply_to_top_id", "thread_id")
    bool_keys = ("forum_topic", "is_exact_account_mention", "is_reply_to_account")
    for row in cases:
        r = row["routing"]
        lex = {k:str(r.get(k) or "") for k in string_keys} | {k:r.get(k) is True for k in bool_keys}
        assert lex == row["lexemes"], row["id"]
        assert canonical_author(**row["author"], routing=r) == row["expected_author"], row["id"]
        assert canonical_source(**row["source"], routing=r) == row["expected_source"], row["id"]


if __name__ == "__main__":
    test_source_projection_reference()
    print("27 source projection cases passed")
