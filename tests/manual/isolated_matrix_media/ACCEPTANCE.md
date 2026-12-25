# Synthetic Matrix voice and secretary acceptance (not yet run)

This is a follow-up script, not a PASS receipt or activation approval. The
[isolated media harness](README.md) verifies duplex PCM transport, not
conversational speech, interruption or secretary behavior. Respect
[the owner's test-only rule](../../../AGENTS.md) and the
[communications ownership contract](../../../docs/COMMUNICATIONS-ARCHITECTURE.md).

## Before enabling calls: required conversation gate

Use only two disposable Matrix/MatrixRTC test bot accounts in a private,
nonfederated test room. Confirm both account refs, devices, room membership,
target, approved isolated stand, enforced network policy and the exact reviewed
backend/voice revisions and image digests. Confirm there is no route to a real
person, owner account, production incident, PSTN, SIP, Android, SMS, or phone
fallback. Do not relax security policy. If any prerequisite is unknown, do not
place the test call. Use a fresh synthetic request ID for the single approved
call; preserve it for readback, never use a new ID to retry.

| Step | Synthetic caller action | PASS observation |
| --- | --- | --- |
| 1 | Answer the test bot's ring and say “Hello, this is the test caller.” | The expected test peer rings and answers; an intelligible greeting is heard and caller speech is recognized by that peer. |
| 2 | Ask “Please say the number seven.” | The caller hears an intelligible answer and the peer receives recognizable caller speech, not merely nonzero PCM. |
| 3 | While the peer is speaking, interrupt with “Stop; say the number nine instead.” | Speech stops or changes promptly, the interruption is recognized and the new answer is intelligible; no overlapping stale answer continues. |
| 4 | Say “Goodbye, end this call.” | Both ends hang up, actual MatrixRTC membership clears, and the terminal receipt for this exact call/request/peer is read successfully. |

Record whether the greeting, recognition, audible response, interruption,
hang-up and final receipt were observed. A queued, ringing, accepted or locally
stopped operation is not a completed call; missing, foreign or uncertain
terminal evidence is UNKNOWN and fails this gate. No second call or alternate
channel is allowed to paper over the result. Zero physical calls and owner
notifications are required. Only a reviewed PASS for this gate and separate
owner/rollout authorization permit enablement.

## After that gate: additional synthetic-only scenarios

These are separate planned acceptance checks, not prerequisites for building
the image pair and not previously executed by the PCM fixture. Keep the same
Matrix-only isolation and consent rule even on an otherwise working system.
Use test-only tool fixtures with no real incident store or external side effect.

| Scenario | Synthetic action / fixture | PASS observation |
| --- | --- | --- |
| Secretary round trip | Within one call, say “Ask the secretary for the test agenda,” then “Open test incident QA-17,” then “Back to the secretary.” | The assistant answers each step in the same call, reads only the fictional incident and returns to secretary context without another call. |
| Slow tool | Ask “Check the test incident,” holding the synthetic tool response until after an audible progress response. | The caller hears genuine progress before the result; the eventual result matches the fixture. No invented result or extra invocation. |
| Unknown tool outcome | Inject a tool result that is explicitly unknown after one attempt; ask “Did that work?” | The assistant says the outcome is unknown, does not replay the tool or fabricate success, and reconciles only the original identity if a trustworthy receipt is available. |
| Late cleanup | Hold the caller's membership cleanup until after recipient exit, then release within a predeclared finite polling deadline. | Both actual participant membership states are checked until clear. A single stale read must not be treated as either successful cleanup or a reason to redial. If the deadline expires or readback is unknown, fail. |
| Delayed final recognition | After input EOF, delay the already-captured final recognition for more than five seconds, within the exact configured worker shutdown budget. | The matching final event and PCM receipt arrive exactly once, are not discarded before the supported deadline, and are tied to the same call/request/peer. An absent or foreign receipt remains UNKNOWN, never completed. |

The last two scenarios are intentional gap probes. Current
[caller code](../../../src/universal_userio/matrix_calls.py) uses a five-second
terminal drain and the current
[worker](../../../src/universal_userio/matrix_call_worker.py) waits up to
`request_timeout + 10` for its engine task. The
[voice engine](../../../src/universal_userio/voice/agentcall_realtime_bridge.py)
flushes pending recognition with a `request_timeout + 2` bound. Derive the
delay and finite end-to-end deadline from the exact revision/configuration,
including any intermediary drain; do not assume a worker allowance proves the
caller supports it. A supported late receipt lost to a shorter drain is a FAIL,
not a reason to relax the test or repeat a call.

For each scenario retain only sanitized, allowlisted outcome fields: exact
reviewed revisions/images, scenario code, confirmed test-only bindings,
pass/fail/unknown, elapsed timings, recognition/cleanup booleans, same-request
and exact-terminal-receipt checks, invocation count and zero physical calls.
Never upload private transcripts, addresses, real account identifiers, tokens,
raw audio or service logs. Record not-run scenarios as NOT RUN. Do not run any
scenario whose isolation, call ownership or terminal evidence is uncertain.
