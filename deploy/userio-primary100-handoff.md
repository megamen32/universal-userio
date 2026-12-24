# Co-located UserIO calls-primary handoff (planned, not executed)

Use the existing [container release procedure](../docs/container-deployment.md)
and [communications ownership contract](../docs/COMMUNICATIONS-ARCHITECTURE.md).
This is a scoped configuration candidate, not authority to migrate the live
gateway or originate a call.

## Why co-location

The portable calls-primary runtime consumes the local Asterisk control socket
and exposes local AgentCall event and control sockets. Splitting the backend
from that runtime without an explicit route leaves event ingress reconnecting
against an absent local socket. Splitting telephony from the device's host
transport also breaks the existing local Asterisk contract. Prefer placing
calls-primary next to the authoritative S21/Asterisk transport on the backend
host when that ownership has been confirmed, rather than exposing raw remote
control. Preserve the separately authorized Matrix/Telegram capabilities.

The example in [userio-primary100.control.example.json](userio-primary100.control.example.json)
is the protected backend `matrix-call-control.json` for a verified local100
calls-primary. Both inbound and outbound use an exact allowlisted owner/socket
pair. Invalid configured paths or permissions do not fall back to another host.
The existing explicit primary88 route remains supported; do not change it until
the owner handoff has succeeded. Telegram already expects the local control
socket; event ingress already accepts `AGENTCALL_RPC_SOCKET` and defaults to
`/run/agentcall/gatewayd.sock`. No public TCP listener or control-socket proxy is
needed for co-location.

## Authorized owner preflight

- Verify current unique voice owner, exact running digest/release, socket paths
  and modes on both hosts, and S21 physical/network attachment and Asterisk
  registration without starting or recovering a call. A running container or
  ADB device alone is not registration or media readiness.
- Check resource headroom, approved deployment window, all active/accepted/
  UNKNOWN receipts and maintenance/idle guard through the established native
  operator. Do not proceed if a call is active or the state is uncertain.
- Snapshot the current approved release receipts, protected route and worker
  configuration, and existing state/archives without printing credentials.
  Keep historical recording hosts and request IDs unchanged. Confirm the
  existing private backend IPC mount and explicit device/lease authorization.
- For K3s, have the infrastructure owner verify the actual node label for the
  device/Asterisk host and pin the calls-primary workload to that node
  (nodeSelector or required node affinity). One replica, no automatic cross-host
  takeover. Reuse the existing verified local Unix mounts and protected config.
  Stage a standby without host device/telephony admission; do not invent a new
  cluster label, broaden permissions, or publish port 9092.

## Ordered handoff

Only the scope-authorized voice operator performs these steps. In the current
native/container architecture use the existing exact immutable image installer
and its idle join; do not use the historical host gateway oneshot as a daemon.

1. Stage the verified image and protected target-local configuration. Verify
   the candidate's standby health and fixture transport without calling a
   person. Do not change the backend route yet.
2. Drain and confirm zero active calls/admissions on the old primary; resolve
   unknown receipts without replay. Stop/disable only the old calling owner
   under its release procedure and verify it no longer accepts calls. Record
   that exact owner/digest and rollback receipt. Never have two primaries.
3. Admit the staged target as calls-primary only once the old primary's
   admission is closed and the target's local Asterisk, S21 lease, event and
   control sockets are proved. The existing backend mount must expose only
   the target's actual IPC. Do not synthesize a socket or use chmod to evade
   operator-owned groups.
4. Atomically install the example route in the existing backend protected
   /etc/userio-containers/matrix-call-control.json (regular, service/root-owned,
   0600) and verify event ingress uses the target's actual gateway socket.
   Keep the SDK/Notice Place transports independently scoped; do not remove
   their existing forward or rebind unrelated sockets. Verify no other
   owner/standby is exporting competing control/events.
5. Read back installed identities, route, socket mode, backend event ingress
   and app readiness. Use the synthetic IPC regression and approved isolated
   Matrix test bot accounts only, with no telephone fallback. Do not treat
   a synthetic test or SIP registration as a real telephone-call acceptance.
   Retain the old image/receipt and archives until the authorized production
   acceptance is complete.

## Rollback

If any gate fails, close new admission, reconcile accepted/unknown receipts,
drain the new owner, then stop it and prove it cannot take calls. Restore the
prior release/owner and its exact recorded route/config only when the new owner
is inactive. Validate the restored single owner and its sockets/readiness.
Never blindly replay a call, roll a database over current state, or restart
the legacy lease adapter. If draining cannot be proven, stop the handoff and
retain uncertain receipts for the operator.

## Acceptance limits

The public UserIO call MCP catalog currently has Matrix, Telegram and DION
operations, not an account-scoped cellular start/get/stop operation. Internal
AgentCall control accepts legacy actions and must not be published as a generic
call API. Cellular outbound admission requires a separately reviewed
account-scoped durable request/receipt contract, owner/recipient authorization
and a confirmed provider binding. This route/config change deliberately does
not add those operations or blindly dial through a raw Unix socket.

Run the isolated regressions:

```sh
PYTHONPATH=src python -m pytest -q tests/test_primary100_control_route.py tests/test_agentcall_ingress.py tests/test_matrix_inbound_calls.py tests/test_noticeplace_calls.py tests/test_secretary_sdk_tunnel.py
```

The fixture includes a real event Unix socket to the UserIO HTTP ingress and
checks explicit route pairs plus protected configuration. It does not exercise
a live gateway, real call, private phone, or real provider credentials.
