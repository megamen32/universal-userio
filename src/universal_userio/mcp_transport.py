"""Newline-delimited JSON-RPC transport for the UserIO MCP surface."""

from __future__ import annotations

import json
from collections import defaultdict, deque
from threading import Condition
from typing import Any, TextIO

from .contracts import UserPrincipal
from .mcp_compaction import COMPACTION_NOTE, compact_tool_result
from .mcp_events import EVENTS_METHODS, EventSubscriptions, EventsError, advertised
from .mcp_surface import TOOL_SPECS, UserIOMcpSurface
from .mcp_annotations import tool_annotations
from .error_formatting import format_tool_error, result_validation_fault, validate_tool_arguments

MODERN_PROTOCOL_VERSION = "2026-07-28"
SUPPORTED_MODERN_PROTOCOL_VERSIONS = [MODERN_PROTOCOL_VERSION]
# Revisions a legacy client may echo inside the modern per-request metadata
# namespace. Such a client still speaks the legacy protocol and must be served
# on the legacy path instead of being rejected as a modern client.
LEGACY_PROTOCOL_VERSIONS = ["2024-11-05", "2025-03-26", "2025-06-18"]
_SERVER_INFO = {"name": "universal-userio", "version": "0.2.0"}
_INSTRUCTIONS = (
    "UserIO reads user-owned conversations and exposes bounded message media to MCP tools. " + COMPACTION_NOTE
)


class ResourceSubscriptionHub:
    """Compatibility notifications for legacy HTTP MCP resource subscriptions."""

    def __init__(self) -> None:
        self._condition = Condition()
        self._subscriptions: dict[str, set[str]] = defaultdict(set)
        self._events: dict[str, deque[dict[str, Any]]] = defaultdict(deque)

    def subscribe(self, user_id: str, uri: str) -> None:
        with self._condition:
            self._subscriptions[user_id].add(uri)

    def unsubscribe(self, user_id: str, uri: str) -> None:
        with self._condition:
            self._subscriptions[user_id].discard(uri)

    def publish(self, user_id: str, uri: str) -> None:
        with self._condition:
            if uri not in self._subscriptions.get(user_id, set()):
                return
            self._events[user_id].append({
                "jsonrpc": "2.0",
                "method": "notifications/resources/updated",
                "params": {"uri": uri},
            })
            self._condition.notify_all()

    def wait(self, user_id: str, timeout: float = 30.0) -> dict[str, Any] | None:
        with self._condition:
            if not self._events[user_id]:
                self._condition.wait(timeout)
            return self._events[user_id].popleft() if self._events[user_id] else None


# REMOVE_AFTER 2027-03-21: replace old Python MCP JSON-RPC dispatch envelope after Rust protocol/schema/notification parity.
def json_rpc_response(
    surface: UserIOMcpSurface, request: Any, *, principal: UserPrincipal | None = None,
    events: EventSubscriptions | None = None,
    subscription_hub: ResourceSubscriptionHub | None = None,
    compact: bool = True,
) -> dict[str, Any] | None:
    if not isinstance(request, dict) or request.get("jsonrpc") != "2.0":
        return _error(None, -32600, "Invalid Request")
    request_id, method = request.get("id"), request.get("method")
    if request_id is None:
        return None
    params = request.get("params", {})
    if not isinstance(params, dict):
        return _error(request_id, -32602, "Invalid params")
    request_meta = params.get("_meta")
    # A client is modern when it asks for a revision this server implements
    # in the modern dialect. The presence of the namespaced metadata key
    # alone does not make a client modern: a legacy client may echo the
    # revision it negotiated there, and rejecting it as modern would fail a
    # client that is perfectly able to work on the legacy path.
    namespaced = isinstance(request_meta, dict) and "io.modelcontextprotocol/protocolVersion" in request_meta
    requested_protocol = request_meta.get("io.modelcontextprotocol/protocolVersion") if isinstance(request_meta, dict) else None
    modern = requested_protocol in SUPPORTED_MODERN_PROTOCOL_VERSIONS
    if namespaced and not modern and requested_protocol not in LEGACY_PROTOCOL_VERSIONS:
        return _error(request_id, -32022, "Unsupported protocol version", {
            "supported": SUPPORTED_MODERN_PROTOCOL_VERSIONS,
            "requested": requested_protocol,
        })
    if modern and not isinstance(request_meta.get("io.modelcontextprotocol/clientCapabilities"), dict):
        return _error(request_id, -32600, "Modern MCP request requires clientCapabilities metadata")
    if modern and method == "initialize":
        return _error(request_id, -32601, "Method not found")
    if method == "server/discover" and not modern:
        return _error(request_id, -32600, "server/discover requires modern MCP metadata")
    try:
        if method == "server/discover":
            can_read = principal is None or surface._store.capability_enabled("read", user_id=principal.user_id)
            result = {
                "resultType": "complete",
                "supportedVersions": SUPPORTED_MODERN_PROTOCOL_VERSIONS,
                "capabilities": {
                    **({"tools": {}} if can_read else {}),
                    **({"resources": {}} if can_read else {}),
                    # Advertised only for a principal that may use it: capabilities are not permissions.
                    **(advertised(surface._store, principal) if events is not None else {}),
                },
                "_meta": {"io.modelcontextprotocol/serverInfo": _SERVER_INFO},
                "instructions": _INSTRUCTIONS,
                "ttlMs": 300000,
                "cacheScope": "private" if principal is not None else "public",
            }
        elif method == "initialize":
            # This transport implements the legacy initialize/initialized era.
            # The 2026-07-28 revision removes this handshake and uses
            # server/discover plus per-request _meta, so never claim it here.
            protocol = "2024-11-05"
            can_read = principal is None or surface._store.capability_enabled("read", user_id=principal.user_id)
            can_subscribe = (
                principal is not None and subscription_hub is not None and can_read
                and not principal.hidden_chats
                and surface._store.capability_enabled("subscribe", user_id=principal.user_id)
            )
            result = {
                "protocolVersion": protocol,
                "serverInfo": _SERVER_INFO,
                "instructions": _INSTRUCTIONS,
                "capabilities": {
                    "tools": {"listChanged": False},
                    # Legacy resource notifications are available only when an HTTP hub is wired.
                    "resources": {"subscribe": can_subscribe, "listChanged": False},
                    **(advertised(surface._store, principal) if events is not None else {}),
                },
            }
        elif method in {"tools/list", "tools/call"}:
            if method == "tools/call":
                tool_name = params.get("name")
                if not isinstance(tool_name, str) or not tool_name:
                    return _finish(request_id, method, _tool_call_result("field name: expected a non-empty string"), modern, principal)
                tool_arguments = params.get("arguments", {})
                if tool_name == "userio.meetings.telemost.start" and isinstance(tool_arguments, dict):
                    # Cached clients may still send this retired flag; it did not authorize entry.
                    tool_arguments = {key: value for key, value in tool_arguments.items() if key != "confirm"}
                spec = next((spec for spec in TOOL_SPECS if spec.name == tool_name), None)
                ignored_fields: tuple[str, ...] = ()
                if spec is not None:
                    try:
                        normalized, ignored_fields = validate_tool_arguments(
                            spec.input_schema, tool_arguments,
                            reject_unknown=not bool(tool_annotations(tool_name).get("readOnlyHint")),
                        )
                        params = {**params, "arguments": normalized}
                    except ValueError as error:
                        return _finish(request_id, method, _tool_call_result(format_tool_error(error)), modern, principal)
            result = surface.dispatch(method, params, principal=principal)
            if method == "tools/call" and ignored_fields and isinstance(result, dict):
                known = ", ".join(spec.input_schema.get("properties", {})) or "none"
                result["warnings"] = [
                    f"field arguments: ignored unexpected fields; allowed: {known}",
                ]
            if method == "tools/call":
                result = dict(result)
                if spec is not None:
                    fault = result_validation_fault(result, spec.input_schema)
                    if fault is not None:
                        result.setdefault("code", result["error"])
                        result["error"] = format_tool_error(fault)
                media_blocks = result.pop("_mcp_content_blocks", [])
                if compact:
                    result = compact_tool_result(params.get("name"), result)
                content = [{
                    "type": "text",
                    "text": json.dumps(result, ensure_ascii=False, separators=(",", ":")),
                }]
                if isinstance(media_blocks, list):
                    content.extend(block for block in media_blocks if isinstance(block, dict))
                result = {
                    "content": content,
                    "structuredContent": result,
                    "isError": result.get("ok") is False,
                }
        elif method == "resources/list":
            result = surface.resource_manifest(principal=principal)
        elif method == "resources/templates/list":
            result = surface.resource_template_manifest(principal=principal)
        elif method == "resources/read":
            uri = params.get("uri")
            if not isinstance(uri, str) or not uri:
                return _error(request_id, -32602, "uri is required")
            result = surface.read_resource(uri, principal=principal)
        elif method in EVENTS_METHODS:
            # A server without the extension answers -32601 (spec); stdio never gets one.
            if events is None:
                return _error(request_id, -32601, "Method not found")
            result = events.dispatch(method, params, principal)
        elif method in {"resources/subscribe", "resources/unsubscribe"}:
            # Keep pre-extension notifications for configured legacy HTTP clients only.
            if modern or subscription_hub is None:
                return _error(request_id, -32601, "Method not found")
            uri = params.get("uri")
            if not isinstance(uri, str) or not uri:
                return _error(request_id, -32602, "uri is required")
            if uri != "userio://inbox/unread":
                return _error(request_id, -32602, "resource is not subscribable")
            if principal is None:
                return _error(request_id, -32603, "subscriptions unavailable")
            if not surface._store.capability_enabled("read", user_id=principal.user_id):
                return _error(request_id, -32003, "read capability disabled")
            if principal.hidden_chats:
                return _error(request_id, -32003, "connection_read_scope_only")
            if not surface._store.capability_enabled("subscribe", user_id=principal.user_id):
                return _error(request_id, -32003, "subscribe capability disabled")
            if method == "resources/subscribe":
                subscription_hub.subscribe(principal.user_id, uri)
            else:
                subscription_hub.unsubscribe(principal.user_id, uri)
            result = {}
        elif method == "ping" and not modern:
            result = {}
        else:
            return _error(request_id, -32601, "Method not found")
    except EventsError as error:
        return _error(request_id, error.code, error.message, error.data)
    except PermissionError as error:
        return _error(request_id, -32003, str(error))
    except KeyError as error:
        return _error(request_id, -32002, str(error).strip("'") or "resource not found")
    except (TypeError, ValueError) as error:
        return _error(request_id, -32602, str(error) or "Invalid params")
    return _finish(request_id, method, result, modern, principal)


def _finish(request_id: Any, method: Any, result: dict[str, Any], modern: bool,
            principal: UserPrincipal | None) -> dict[str, Any]:
    """Wrap one result; every modern success or tool error gets the same envelope."""
    if modern:
        result = dict(result)
        result.setdefault("resultType", "complete")
        if method in {"tools/list", "resources/list", "resources/templates/list"}:
            result.setdefault("ttlMs", 300000)
            result.setdefault("cacheScope", "private" if principal is not None else "public")
        if method != "server/discover":
            result.setdefault("_meta", {"io.modelcontextprotocol/serverInfo": _SERVER_INFO})
    return {"jsonrpc": "2.0", "id": request_id, "result": result}


def sse_message(payload: dict[str, Any]) -> bytes:
    data = json.dumps(payload, ensure_ascii=False, separators=(",", ":"))
    return f"event: message\ndata: {data}\n\n".encode()



def _tool_call_result(message: str) -> dict[str, Any]:
    payload = {"ok": False, "error": message}
    return {
        "content": [{"type": "text", "text": json.dumps(payload, ensure_ascii=False, separators=(",", ":"))}],
        "structuredContent": payload,
        "isError": True,
    }


def _error(request_id: Any, code: int, message: str, data: dict[str, Any] | None = None) -> dict[str, Any]:
    error = {"code": code, "message": message}
    if data is not None:
        error["data"] = data
    return {"jsonrpc": "2.0", "id": request_id, "error": error}


# REMOVE_AFTER 2027-03-21: replace Python stdio MCP transport once Rust framing, authentication and resource subscriptions match.
class StdioJsonRpcTransport:
    def __init__(self, surface: UserIOMcpSurface, input_stream: TextIO, output_stream: TextIO) -> None:
        self._surface, self._input, self._output = surface, input_stream, output_stream

    def serve(self) -> None:
        for line in self._input:
            try:
                request = json.loads(line)
                response = json_rpc_response(self._surface, request)
                if response is not None:
                    self._write(response)
            except Exception:
                self._write(_error(None, -32600, "Invalid Request"))

    def _write(self, payload: dict[str, Any]) -> None:
        json.dump(payload, self._output, ensure_ascii=False, separators=(",", ":")); self._output.write("\n"); self._output.flush()
