"""Actual legacy MCP metadata, synthetic principals and capability values only."""
import json
from pathlib import Path
from types import SimpleNamespace
from universal_userio.contracts import UserPrincipal
from universal_userio.mcp_surface import TOOL_SPECS, TOOL_CAPABILITIES, UserIOMcpSurface
from universal_userio.mcp_annotations import PROVEN_READ_TOOLS
from universal_userio.token_permissions import READ_ONLY_TOOLS

ROOT = Path(__file__).resolve().parents[1]
FIXTURE = ROOT / "rust/userio-core/tests/fixtures/mcp_read_catalog.json"
SOURCE = ROOT / "rust/userio-core/src/mcp_read_catalog.rs"
NAMES = {
    "userio.channels.list", "userio.channels.search",
    "userio.workspace.policy.get", "userio.workspace.policy.chats.list",
    "userio.workspace.policy.evaluate", "userio.inbox.list_new",
    "userio.conversation.get", "userio.accounts.list",
}


def descriptors():
    assert NAMES <= PROVEN_READ_TOOLS & READ_ONLY_TOOLS
    assert all(TOOL_CAPABILITIES[name] == "read" for name in NAMES)
    return [spec.as_dict() for spec in TOOL_SPECS if spec.name in NAMES]


def actual_manifest(*, read=True, read_only=False, meeting=False, messenger=False, service=False):
    principal = UserPrincipal("fixture-owner", "fixture", "owner", service_account=service,
        read_only=read_only, meeting_recorder=meeting, messenger_accounts=() if messenger else None)
    store = SimpleNamespace(capability_enabled=lambda name, **_: read if name=="read" else False)
    return [spec for spec in UserIOMcpSurface(store, SimpleNamespace(), principal=principal)
                .tool_manifest(principal=principal)["tools"] if spec["name"] in NAMES]


def test_catalog_is_exact_legacy_descriptor_metadata_not_support_claim():
    cases = json.loads(FIXTURE.read_text())
    assert descriptors() == cases["descriptors"]
    for case in cases["principal_cases"]:
        actual = actual_manifest(**case["principal"])
        assert [x["name"] for x in actual] == case["legacy_names"]
        assert actual == [x for x in cases["descriptors"] if x["name"] in case["legacy_names"]]
    # Production static data cannot drift from actual source, including order.
    source = SOURCE.read_text()
    raw = source.split('const LEGACY_DESCRIPTORS: &str = r#"',1)[1].split('"#;',1)[0]
    assert json.loads(raw) == descriptors()
    assert "restrict_mcp_tail" in source
    assert "VerifiedHandlerSupport" in source
    assert "Unavailable" in source
    assert "pub fn" not in source and "AdmittedOwner" not in source


def test_actual_catalog_full_support_intersection_preserves_legacy_order():
    all_descriptors = descriptors()
    support = {"userio.accounts.list", "userio.workspace.policy.evaluate"}
    assert [row["name"] for row in all_descriptors if row["name"] in support] == [
        "userio.workspace.policy.evaluate", "userio.accounts.list"]
    assert actual_manifest(read=False) == []
