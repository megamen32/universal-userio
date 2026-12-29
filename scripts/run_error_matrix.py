"""Exercise every MCP tool's caller-error envelope on an isolated SQLite store."""
from __future__ import annotations

import argparse
import json
from pathlib import Path
from typing import Any

from universal_userio.contracts import UserPrincipal
from universal_userio.error_formatting import format_tool_error, validate_tool_arguments
from universal_userio.mcp_annotations import tool_annotations
from universal_userio.mcp_surface import TOOL_SPECS, UserIOMcpSurface
from universal_userio.mcp_http import McpHttpEndpoint
from universal_userio.service import UserIOService
from universal_userio.store import SQLiteUserIOStore


def sample(spec: dict[str, Any]) -> Any:
    kind = spec.get("type")
    if kind == "string":
        return "missing-id"
    if kind == "integer":
        return 1
    if kind == "number":
        return 1.0
    if kind == "boolean":
        return True
    if kind == "array":
        return []
    if kind == "object":
        return {}
    return None


def ordinary(spec: Any) -> dict[str, Any]:
    props = spec.input_schema.get("properties", {})
    return {name: sample(field) for name, field in props.items() if name in spec.input_schema.get("required", ())}


def wrong_value(spec: dict[str, Any]) -> Any:
    kind = spec.get("type")
    if kind == "string":
        return 1
    if kind in {"integer", "number"}:
        return "wrong"
    if kind == "boolean":
        return "wrong"
    if kind == "array":
        return "wrong"
    if kind == "object":
        return "wrong"
    return "wrong"


def classify(answer: str) -> str:
    lowered = answer.lower()
    if "traceback" in lowered or "internal" in lowered:
        return "unsafe_internal"
    if '"warnings":' in lowered:
        return "warning_ignored"
    if '"ok":false' in lowered and ("field " in lowered or "required" in lowered or "allowed:" in lowered):
        return "actionable_validation"
    if "read_only_token" in lowered:
        return "scope_refusal"
    if '"ok":true' in lowered:
        return "accepted"
    if "not found" in lowered or '"results":[]' in lowered or '"conversation":null' in lowered:
        return "empty_or_not_found"
    return "opaque_or_provider"


def response(endpoint: McpHttpEndpoint, name: str, arguments: dict[str, Any]) -> str:
    result = endpoint.post({
        "jsonrpc": "2.0", "id": 1, "method": "tools/call",
        "params": {"name": name, "arguments": arguments},
    }, principal=endpoint._surface._principal)
    if "error" in result:
        return str(result["error"].get("message", ""))
    structured = result.get("result", {}).get("structuredContent", {})
    return json.dumps(structured, ensure_ascii=False, separators=(",", ":"))


def run(db: Path) -> list[dict[str, str]]:
    store = SQLiteUserIOStore(db)
    service = UserIOService(store, object(), object())
    principal = UserPrincipal(store.default_user_id, "matrix", "owner", read_only=True)
    surface = UserIOMcpSurface(store, service, principal=principal)
    endpoint = McpHttpEndpoint(surface)
    rows: list[dict[str, str]] = []
    try:
        for spec in TOOL_SPECS:
            args = ordinary(spec)
            props = spec.input_schema.get("properties", {})
            required = spec.input_schema.get("required", ())
            if required or not props:
                answer = response(endpoint, spec.name, {})
                rows.append({"tool": spec.name, "case": "missing", "answer": answer, "classification": classify(answer)})
            wrong_field = next(iter(props), None)
            wrong = dict(args)
            if wrong_field:
                wrong[wrong_field] = wrong_value(props[wrong_field])
            else:
                wrong["wrong"] = "wrong"
            answer = response(endpoint, spec.name, wrong)
            rows.append({"tool": spec.name, "case": "wrong_type", "answer": answer, "classification": classify(answer)})
            extra = dict(args)
            extra["unknown_field"] = "unexpected"
            answer = response(endpoint, spec.name, extra)
            rows.append({"tool": spec.name, "case": "unknown_extra", "answer": answer, "classification": classify(answer)})
            missing_id = dict(args)
            for field in props:
                if field.endswith("id") or field.endswith("_ref") or field in {"conversation_id", "message_id", "call_id", "draft_id", "share_id", "action_id", "meeting_id"}:
                    missing_id[field] = "missing-id"
            answer = response(endpoint, spec.name, missing_id)
            rows.append({"tool": spec.name, "case": "nonexistent_id", "answer": answer, "classification": classify(answer)})
            channel = dict(args)
            channel_field = "channel" if "channel" in props else None
            if channel_field:
                channel[channel_field] = "Telegram"
                answer = response(endpoint, spec.name, channel)
                rows.append({"tool": spec.name, "case": "person_channel", "answer": answer, "classification": classify(answer)})
    finally:
        store.close()
    return rows


def main() -> None:
    parser = argparse.ArgumentParser()
    parser.add_argument("db", type=Path)
    parser.add_argument("--markdown", type=Path)
    args = parser.parse_args()
    rows = run(args.db)
    if args.markdown:
        args.markdown.parent.mkdir(parents=True, exist_ok=True)
        counts = {}
        for row in rows:
            key = (row["case"], row["classification"])
            counts[key] = counts.get(key, 0) + 1
        lines = ["# UserIO tool-error matrix", "", f"Cases: {len(rows)} rows across {len(TOOL_SPECS)} tools.", "", "## Classification counts", "", "| Case | Classification | Count |", "|---|---|---:|"]
        for (case, classification), count in sorted(counts.items()):
            lines.append(f"| {case} | {classification} | {count} |")
        lines += ["", "## Answers", "", "| Tool | Case | Classification | Answer |", "|---|---|---|---|"]
        for row in rows:
            answer = row["answer"].replace("|", "\\|").replace("\n", " ")
            lines.append(f"| `{row['tool']}` | {row['case']} | {row['classification']} | `{answer[:300]}` |")
        args.markdown.write_text("\n".join(lines) + "\n")
    print(json.dumps(rows, ensure_ascii=False, indent=2))


if __name__ == "__main__":
    main()
