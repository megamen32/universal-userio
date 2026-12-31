"""Execute legacy attachment structural slice only, no content or effects."""
import ast
import json
from collections.abc import Mapping
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
FIXTURE = ROOT / "rust/userio-core/tests/fixtures/inbox_attachment_descriptors.json"


def reference():
    tree = ast.parse((ROOT / "src/universal_userio/adapters.py").read_text())
    fn = next(n for n in tree.body if isinstance(n, ast.FunctionDef)
              and n.name == "inbox_message_from_envelope")
    start = next(i for i, n in enumerate(fn.body) if isinstance(n, ast.Assign)
                and isinstance(n.targets[0], ast.Name) and n.targets[0].id == "raw_attachments")
    stop = next(i for i, n in enumerate(fn.body) if isinstance(n, ast.Assign)
                and isinstance(n.targets[0], ast.Name) and n.targets[0].id == "transcripts")
    code = compile(ast.Module(body=fn.body[start:stop], type_ignores=[]),
                   "<legacy descriptors>", "exec")
    raw_cases = [
        None, "", {}, 1, [], [None, 42, False, [], "not-object"],
        [None, {"kind":"file"}, 7, {"kind":"image", "idx":99}],
        [{"kind":"document","content_type":"application/pdf","filename":"fictional.pdf",
          "src":"fictional-reference","attachment_id":"fictional-a",
          "provider_ref":"fictional-p","provider_media_id":"fictional-m",
          "transcript": False,"transcription_status":"pending","transcription_model":"fictional",
          "unknown":"omit","idx":99,"size":12}],
        [{"kind": None,"content_type":"","filename":False,"src":0,"provider_ref":[],
          "provider_media_id":{},"transcript":None,"transcription_status":None,"size":None}],
        [{"kind":{"opaque":1},"content_type":["opaque"],"filename":1,"extra":2}],
        [{"size":1},{"size":2.5},{"size":" 003 "}],
    ] + [[{"kind": "file", "size": size}] for size in
        (None, True, False, 0, 1, -3, 10.99, -10.99, 0.1, -0.1,
         9007199254740992, 18446744073709551615, -9223372036854775808,
         "", "  ", "0", "-0", "+000", "-0012", "+42", "1_000", "1__0",
         "_1", "1_", "+_1", "1.0", "1e2", "0x12", "nan", "  -7  ",
         "\u001c1", "\u001f1", "١٢٣", "１２３", "१_२", "−1", "²", "九",
         "1237940039285380274899124224", "-1237940039285380274899124224",
         [], [1], {}, {"opaque":1})]
    cases = []
    for raw in raw_cases:
        namespace = {"payload": {"attachments": raw}, "Mapping": Mapping, "Any": object}
        exec(code, namespace)
        expected = namespace["parsed_attachments"]
        # The Rust representation uses exact decimal size lexemes so large
        # Python integers cannot round on an intermediate JSON number.
        for item in expected:
            if "size" in item:
                item["size_decimal"] = str(item.pop("size"))
        cases.append({"raw":raw,"expected":expected})
    return cases


def test_exact_legacy_inbox_descriptor_reference():
    assert reference() == json.loads(FIXTURE.read_text())
