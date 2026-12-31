"""Legacy configuration grouping reference, then conservative unique-entry predecessor."""
import json
import runpy
from pathlib import Path
ROOT = Path(__file__).resolve().parents[1]
FIXTURE = ROOT / "rust/userio-read-store/tests/fixtures/configured_telegram_registry_entry.json"

def reference():
    prior=runpy.run_path(str(ROOT/"tests/test_rust_connector_registry_config_metadata_reference.py"))["reference"]()
    cases=[]
    for case in prior:
        # Source grouping comes from actual legacy inert constructor pass.
        groups=case["expected"]
        if not isinstance(groups,list):
            continue
        selected=next((group for group in groups if group["owner"]=="fictional-owner"
                       and group["account"]=="fictional-account"),None)
        # New conservative metadata prerequisite, not a legacy registry grant:
        # without actual discovery, multiple configured slots stay ambiguous.
        if selected is None: expected={"error":"missing"}
        elif len(selected["entries"])!=1: expected={"error":"ambiguous"}
        else:
            entry=selected["entries"][0]
            if entry["kind"]!={"http_shape":True}: expected={"error":"local"}
            else: expected={key:entry[key] for key in ("slot","max_bytes","max_index")}
        cases.append(dict(entries=case["entries"],declared=case["declared"],expected=expected))
    return cases

def test_legacy_config_group_and_conservative_unique_entry_reference():
    assert reference()==json.loads(FIXTURE.read_text())
