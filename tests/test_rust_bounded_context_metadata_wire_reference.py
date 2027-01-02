from test_rust_bounded_context_final_budget_reference import legacy_budget
from pathlib import Path
import re
SOURCE=Path(__file__).resolve().parents[1]/"rust/userio-read-store/src/bounded_context_metadata_wire_tests.rs"
def test_ordered_metadata_wire_fixture_matches_actual_legacy():
    expected=re.search(r'const WIRE: &str = r#"(.*?)"#;',SOURCE.read_text()).group(1)
    row={"message_rowid":7,"source":" local ","message_id":" toy ","sender":"  Ёж\x1c toy  ","direction":" in  coming ","received_at":1700000000.125,"body":"","attachments":[{"kind":"document","content_type":None,"filename":"x\nё","size":0,"attachment_id":"","src":"discard"}]}
    _,wires=legacy_budget([row],1000)
    assert wires==[expected]

def test_first_eight_and_null_vs_empty_attachment_shape():
    row={"message_rowid":7,"source":" local ","message_id":" toy ","sender":"  Ёж\x1c toy  ","direction":" in  coming ","received_at":1700000000.125,"body":"","attachments":[{"kind":None} for _ in range(9)]}
    _,wires=legacy_budget([row],1000)
    assert wires[0].endswith('"attachments":[{},{},{},{},{},{},{},{}],"body_truncated":false}')
