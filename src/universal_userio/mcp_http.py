"""HTTP-facing composition for the transport-independent UserIO MCP surface."""

from __future__ import annotations

from typing import Any

from .contracts import UserPrincipal
from .mcp_surface import UserIOMcpSurface
from .mcp_transport import json_rpc_response, sse_message


# REMOVE_AFTER 2027-03-21: remove old Python MCP HTTP/SSE endpoint after Rust authenticated session, error and event-stream parity.
class McpHttpEndpoint:
    """Own HTTP MCP request dispatch; events arrive through the MCP Events extension."""

    def __init__(self, surface: UserIOMcpSurface) -> None:
        self._surface = surface

    def post(
        self, request: Any, *, principal: UserPrincipal
    ) -> dict[str, Any] | None:
        return json_rpc_response(self._surface, request, principal=principal)

    @staticmethod
    def encode_sse(payload: dict[str, Any]) -> bytes:
        """Encode a JSON-RPC response for an HTTP SSE response."""

        return sse_message(payload)

    @staticmethod
    def unauthorized(base_url: str) -> tuple[dict[str, str], dict[str, str]]:
        metadata = base_url + "/.well-known/oauth-protected-resource"
        return (
            {"error": "unauthorized"},
            {"WWW-Authenticate": f'Bearer resource_metadata="{metadata}"'},
        )
