"""Compare thirty ordinary read-tool calls against a baseline checkout."""
from __future__ import annotations
import json
import sys
from pathlib import Path
from universal_userio.contracts import UserPrincipal
from universal_userio.mcp_annotations import tool_annotations
from universal_userio.mcp_http import McpHttpEndpoint
from universal_userio.mcp_surface import TOOL_SPECS, UserIOMcpSurface
from universal_userio.service import UserIOService
from universal_userio.store import SQLiteUserIOStore

def sample(spec):
    kind = spec.get("type")
    return {"string":"missing-id", "integer":1, "number":1.0, "boolean":True, "array":[], "object":{}}.get(kind)

def main(path: str):
    store = SQLiteUserIOStore(Path(path))
    principal = store.owner()
    endpoint = McpHttpEndpoint(UserIOMcpSurface(store, UserIOService(store, object(), object()), principal=principal))
    selected = [spec for spec in TOOL_SPECS if tool_annotations(spec.name).get("readOnlyHint")]
    selected = (selected + selected[:3])[:30]
    rows = []
    for spec in selected:
        args = {field: sample(spec.input_schema["properties"][field]) for field in spec.input_schema.get("required", ())}
        payload = endpoint.post({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":spec.name,"arguments":args}}, principal=principal)
        structured = payload.get("result", {}).get("structuredContent", {})
        rows.append({"index":len(rows)+1,"tool":spec.name,"arguments":args,"ok":structured.get("ok"),"error":structured.get("error"),"warnings":structured.get("warnings")})
    store.close()
    print(json.dumps(rows, ensure_ascii=False, indent=2))

if __name__ == "__main__":
    main(sys.argv[1])
