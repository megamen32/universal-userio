# Cellular admission contract (internal prerequisite, not a dial API)

The current gateway legacy `prepare` action chooses the voice deployment's
configured outbound target, generates a fresh random call UUID and creates
only in-memory prepared state before originating. Its response is not a
caller-owned durable admission. It does not supply typed owned get/stop by
caller request ID. UserIO's installed calling MCP surface must not simply
wrap that control socket or advertise a cellular call capability.

## Implemented prerequisite

`universal_userio.phone_admission` implements pure exact binding validation,
an atomic durable reservation ledger and a redacted typed provider evidence
validator. The module has no provider implementation, no call manager
registration and no runtime or MCP wiring.

- Binding must come from an existing protected deployment-owned record
  linking the authenticated user, enabled phone account and exact canonical
  target. A request cannot provision or change that binding. Require the exact
  confirmed recipient, explicit true confirmation, stable bounded request ID,
  bounded purpose/greeting and finite duration. No contact inference, aliases,
  arbitrary hostname/number discovery or owner defaults.
- Persist the reservation before any possible provider dispatch. The unique
  call ID is bound to owner/request identity. The private record fingerprints
  the entire request. Publish fully written 0600 bytes without overwrite and
  fsync the directory before returning a new reservation; duplicate and
  uncertain outcomes cannot create another reservation. No recipient number or
  spoken text appears in the receipt. The fingerprint and metadata still
  belong in service-owned private storage.
- A new reservation is **not** an accepted, sent or ringing call; provider
  contacted remains unknown. Reopened reservations remain unknown and must
  not be re-dispatched. Corrupt, oversized, unprivate or symlinked receipts
  fail closed. Existing receipts survive process restart.
- Only the owner can read or request stop for a receipt. Until an owned
  provider stop contract is verified, stop returns a transport-unavailable
  error and does not initiate a call or terminate unrelated calls.
- Typed provider evidence must match the original admission, owner, exact
  account and target. Project only the admission and provider call IDs,
  consistent state, contacted/ended facts; no recipient details. Get and stop
  reconciliation must retain the same already-known provider UUID. No guessed
  completion, fallback or redial.

## Required next voice-side operations (proposed internal protocol)

Names below describe the typed internal protocol implemented by
\`PhoneVoiceContract\` with an injected \`OwnedPhoneProvider\`. The fixture has
no default provider and these are not installed API or MCP endpoints:

| Operation | Required semantics |
| --- | --- |
| start | Validate the configured account-owner-target binding again on the actual voice owner. Use the existing immutable admission ID for a durable voice-side reservation and provider UUID. Verify exactly one primary owns S21/Asterisk; no call if absent. Before any originate persist the attempt as possibly contacted, so an ambiguous response cannot be replayed. |
| get | Read/reconcile that admission ID and the same provider UUID without starting a call. Reopening after crash must keep uncertain status; only actual lifecycle evidence proves ringing, active or terminal. |
| stop | Require the same owner, account, admission and exact provider UUID; only a proved, owned active call may be stopped, using an idempotent stop receipt. No global Asterisk channel cleanup or unrelated hangup. If unknown or unavailable, report it and reconcile without replay. |

Voice-side provider evidence is a private typed record with admission ID,
owner user ID, account ref, exact target, provider call UUID (when known),
status, `provider_contacted` and `ended`. The validator requires exact
identity and consistent state: accepted/ringing/active means contacted with
known UUID and not ended; completed/unanswered/stopped/failed means contacted
with known UUID and proved terminal; unknown is not terminal; not_admitted
requires proof no contact and no provider UUID. These facts are not
interchangeable. A provider implementation still must prove they come from its
actual owned runtime rather than a self-asserted frame.

The internal facade verifies an injected provider through the same typed
start/get/stop contract over a synthetic Unix socketpair fixture. Start
reserves the local admission before any provider interaction, then requires
an exact provider read proving not_admitted; unavailable, ambiguous or
already-admitted reads never dispatch. A returned provider UUID is immutable
across restarts. Stop is allowed only for the proved active owned UUID,
after an atomic immutable stop-intent reservation; repeated stop reconciles
by read only. The runtime provider still must prove durable state and the
actual S21/Asterisk ownership before registration in the public UserIO call
catalog. Until then cellular voice is explicitly unsupported; do not call the raw legacy prepare action in place of a typed
provider. The separate primary voice owner handoff must restore event
ingress independently, without opening outgoing telephone admission.

## Fixture verification

```sh
PYTHONPATH=src python -m pytest -q tests/test_phone_admission.py tests/test_phone_voice_contract.py
```

Tests use only reserved synthetic target strings, local private temporary
files, concurrent transactions and synthetic evidence frames. No real
provider, credentials, voice process, or calls are used.

## Independent voice-side provider prerequisite

The stacked `voice.owned_asterisk_phone.OwnedAsteriskPhone` implements the
private provider protocol with a second, separate service-owned ledger.
The caller admission UUID is the AudioSocket UUID; the complete reservation
is fsynced before an injected originate can run. An exclusive-owner gate and
an exact lifecycle observation must support absence before a fresh dispatch;
unavailable observation, orphaned terminal/stop markers, or conflicting evidence
fail closed. A CLI exit code is not lifecycle evidence. The injected effect
must prove exact UUID lifecycle: a positive ringing/active observation, or a
proved terminal event. A terminal receipt is immutable even across restart and
cannot regress to active. A hangup has a separate irreversible local intent
marker; no match/nonzero exit/timeout remains unknown until an exact terminal
event is observed, and duplicate requests never reissue it.

The adapter has **no real effect implementation**. A runtime Asterisk/AMI
adapter must prove an authoritative durable ledger (not an arbitrary restored
empty directory), exact call correlation, the exclusive primary lease held
through every effect, and terminal evidence from the actual owned channel.
The legacy `asterisk -rx` return code, absence of a channel in a poll, or an
AudioSocket session's end alone does not prove a completed cellular call.
No raw legacy prepare or public call catalog wiring is included. The
independent event-ingress primary handoff need not wait for this feature.

Synthetic verification, including a real Unix socketpair and a child Python
process standing in for the originate/stop CLI (no real phone or Asterisk):

```sh
PYTHONPATH=src python -m pytest -q tests/test_phone_admission.py tests/test_phone_voice_contract.py tests/test_owned_asterisk_phone.py
```
