# Native UserIO transport bootstrap

This **candidate** binary is deliberately not the production UserIO daemon.
It binds only IPv4 loopback, with the explicit CLI `--port <0..65535>`;
port 0 selects an ephemeral port. No environment fallback, configurable
bind address, proxy, provider connection, store opening, or credentials.
After binding, it flushes one listener line on stdout. Normal OS process
termination stops this stateless bootstrap.

- GET /healthz: 200 process liveness only.
- GET /readyz: 503 unconditionally; the trusted admission and real service
  dependency composition has not been installed.
- Other GET routes: 404; non-GET: 405. The 405 carries `Allow: GET` for the
  two exact probe targets, and an empty Allow for unavailable targets.
  A missing, duplicate or wrong Host or
  non-loopback peer is rejected, and there is no CORS grant.

This is not yet a replacement for Python HTTP. A future adapter must bind the
existing authenticated owner/account scope to the internal read-only
router, and must prove real service readiness and route parity before
admitting a data route. Localhost is not authorization. No synthetic owner
identity or fallback exists here; no production defaults are changed.
Only run this manually for isolated synthetic acceptance until the operator
approves a fully integrated release.

The backend image build packages this candidate as an inactive executable at
`/usr/local/bin/userio-native-server`, with its locked source inputs and a
non-executing artifact digest check. The Python supervisor remains the only
selected backend entrypoint. Packaging does not grant permission to start
this binary or imply service readiness.
