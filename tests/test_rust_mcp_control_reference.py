"""Pure legacy MCP control entrypoint, no auth, storage, transport or tool effects."""
import json
from pathlib import Path
from types import SimpleNamespace
from universal_userio.mcp_transport import json_rpc_response

ROOT = Path(__file__).resolve().parents[1]
NATIVE = ROOT / "rust/userio-core"


def evaluate(case, descriptors):
    def dispatch(method, params, *, principal):
        assert method == "tools/list"
        return {"tools": descriptors if case["read"] else []}
    store = SimpleNamespace(capability_enabled=lambda name, *, user_id:
                            {"read":case["read"], "subscribe":case["subscribe"]}[name])
    surface = SimpleNamespace(_store=store, dispatch=dispatch)
    return json_rpc_response(surface, case["request"],
                             principal=SimpleNamespace(user_id="fictional-owner"))


def test_actual_legacy_mcp_control_reference():
    fixture = json.loads((NATIVE / "tests/fixtures/mcp_control.json").read_text())
    descriptors = json.loads((NATIVE / "tests/fixtures/mcp_read_catalog.json").read_text())["descriptors"][:2]
    for case in fixture:
        assert evaluate(case, descriptors) == case["expected"]
    assert (NATIVE / "src/mcp_control.rs").is_file()
