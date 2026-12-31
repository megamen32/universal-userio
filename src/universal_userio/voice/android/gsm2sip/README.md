# GSM2SIP UDP registrar failover

This Kotlin/JVM source is for the GSM2SIP Android transport, not the UserIO
connector gateway. See [communications ownership](../../../../../docs/COMMUNICATIONS-ARCHITECTURE.md).
It contains no account or deployment configuration. The terminology
“confirmed” below refers to SIP registration, not a call or a user decision.

## Integration contract

Add `PublicSipEndpoints.kt` to the GSM2SIP Android build in package
`com.callagent.gateway.net`. Instantiate one policy per configured account.
Feed it the externally configured ordered `host:port` list (up to eight
distinct DNS names or IPv4 host/port pairs; IPv6 literals are not accepted
by this input format). An ordinary bare host returns no failover policy and
retains the single-host path. DNS lookup, socket binding, address family,
contact URI, credentials, SIP transport, and refresh scheduling stay with
the Android bridge. This policy supports UDP only.

- On startup, network change, socket replacement, or stop, call
  `replaceBinding`. Pass `true` for a changed network (fresh endpoint
  order and cooldowns), `false` for a replacement socket on the same
  network (retain candidate and cooldowns). Capture the returned binding
  in that socket's reader and scheduled work; never look up the latest
  binding inside an old callback. Clear published readback when replacing it,
  and serialize externally visible updates with lifecycle changes.
- Ask `target` using a monotonic clock and the **existing call-idle gate**
  as `maySwitch`. A candidate is not readback. A null result means wait
  for the normal registration tick; never busy-loop. Resolve it on the
  configured network and pass the exact resolved UDP destination to
  `begin` before sending. Use a fresh Via branch for every new SIP
  transaction and the original wire request for retransmits. Report local
  DNS/transport failure before sending via `transportUnavailable`; for
  an unanswered armed transaction drive `timeout` at its original deadline.
- Feed response status, real UDP source, and `RegisterKey.fromHeaders`
  from the existing SIP reader into `receive`. Only `CONFIRMED` publishes
  the policy's `readback` as the registered route. Challenges, provisional
  responses, mismatches and late packets are not readback. Discard readback
  on failure/timeout and never use this policy to move a live call.
- On `CHALLENGE`, use the existing SIP stack to build the correct `401`
  Authorization or `407` Proxy-Authorization REGISTER. Call `authenticate`
  before sending it; it must have the same Call-ID, a higher CSeq, and a
  fresh Via branch. It keeps the original deadline. Only one additional
  challenge is allowed if the SIP stack verifies `stale=true` with a different
  nonce and passes `staleWithNewNonce`. Use `rejectChallenge` if no supported
  authenticated request can be sent.
- Timeout and transient statuses `408`, `500`, `502`, `503`, `504` allow
  trying a non-cooling candidate. Explicit registration or auth refusals
  suspend automatic attempts even after rebinding; only explicit retry via
  `retryRejected` or reconfiguration resumes them. A confirmed registrar remains the candidate
  for its next refresh; there is no speculative failback.

Run from the root with a JDK, Kotlin/JVM compiler, and pytest:

```sh
python -m pytest -q tests/test_gsm2sip_registrar_policy.py
```

The tests compile this exact source and use loopback UDP fixtures, with
no SIP server, Android device, or calls. The fixture simulates the SIP
reader and Digest exchange; it is not a replacement SIP/auth stack.

The public source does not install or activate an Android build. After a
pinned public revision is verified in the downstream build and rollback is
available, switch that build to this source and remove its inline failover
policy in the same change. Do not retain both active implementations or
remove the current patch before verifying the replacement.

The policy originates from the GSM2SIP Android failover work. This source
is MIT; preserve the repository license and the included [upstream MIT
notice](UPSTREAM-LICENSE) when incorporating it into
[pulpoff/gsm2sip](https://github.com/pulpoff/gsm2sip).
