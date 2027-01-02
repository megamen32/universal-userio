# Native UserIO transport bootstrap

This **candidate** binary is deliberately not the production UserIO daemon.
It binds only IPv4 loopback, with the explicit CLI `--port <0..65535>`;
port 0 selects an ephemeral port. An explicit `--legacy-loopback-env` instead
reads the existing core's `USERIO_PORT` (default 18093 if absent) and accepts
`USERIO_HOST` only if absent or exactly `127.0.0.1`. Explicit `--port` never
reads these variables, and either syntax retains the same loopback listener.
No implicit environment fallback, configurable bind address, proxy,
provider connection, or credential admission.
After binding, it flushes one listener line on stdout. Normal OS process
shutdown on Linux handles SIGTERM/SIGINT even as container PID 1: the signal
only sets a stop flag, idle receive polls at 100 ms, an already admitted
synchronous probe completes and the owned listener is dropped. No new request
is admitted after shutdown is observed. Other platforms explicitly refuse
startup because this lifecycle is Linux-specific. No provider or store handles
are composed yet; their drain/cleanup and full readiness remain pending.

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

## Isolated native runtime image

The explicit `native-server` Dockerfile target contains the locked Rust server
and the same locked Telegram connector artifact as the existing backend, with
exact build-source and binary SHA-256 receipts. It contains no Python supervisor,
provider configuration or data, and runs as the same non-root principal.
The connector is packaged but not started. The existing trusted process
configuration and the established worker identity must be composed before it
can be started; the example configuration alone is not a real worker binding.
The existing backend and default final image remain unchanged. For the
bootstrap only, in a disposable local environment:

```sh
docker build --target native-server -t userio-native-server-fixture .
docker run --rm --network none --read-only userio-native-server-fixture --port 0
```

The CLI still requires the explicit port or explicit legacy-loopback mode.
No port is published or exposed; the listener is loopback-only inside the
isolated container. The hosted image smoke
checks the actual PID 1 executable, source and binary receipts, liveness,
refused data route, **503 readiness**, and a clean exit on bounded SIGTERM. This is executable bootstrap
acceptance, not full native UserIO parity, service readiness, an authorized
production deployment, or a replacement for Python yet. No runtime fallback is
selected by the image target.
