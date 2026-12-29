# Rust runtime migration: calls, voice, archives, transcription and meetings

Status: 2026-12-29; source inventory at `c2221b128b093c4dd65c0425f4debcf0266a5b6c`. This is a staged migration plan, not implementation or production acceptance. The source markers are retirement deadlines for each named old runtime boundary, not authority to disable a service or delete recordings, policies, provider SDKs or old receipts. Each milestone must ship its replacement and show parity before removal.

## Existing implementations and explicit non-targets

| Area | Actual implementations at the baseline | Retain and reuse |
|---|---|---|
| Phone/call gateway | Python `src/universal_userio/voice/agentcall_realtime_bridge.py` (CallController, AudioSocket, prepare/readiness/turn/answer/stop, 5044-line monolith), `agentcall_incoming_agi.py`, `agentcall_dot.py`, `agentcall_session_mcp.py`, `agentcall_secretary_api.py`, `agentcall_ingress.py` | Existing Asterisk/SIP/AGI and owner Dot gateway are provider protocol boundaries, not alternate account owners. Keep exact account/peer and consent/quiet-hour admission, actual PCM/terminal receipt, private socket ownership, phone keys, model routing and secretary scopes. |
| Telegram calls | Python `telegram_calls.py`, `telegram_call_transport.py`, `telegram_call_worker.py`; provider relay/GramJS owns the already connected Telegram account. Rust `connectors/telegram-grammers` and `connectors/telegram-session-host` implement applicable account/session operations, not a proven Rust voice transport. | Register an account-bound call adapter on the existing session owner. Per `docs/telegram-call-transport.md`, the pinned ntgcalls native wheel has a Python 3.10 compatibility boundary. Do not copy StringSession, create a second logged-in client or grant generic phone RPC. |
| Matrix calls | Python `matrix_calls.py` outbound/claims and `matrix_call_worker.py`; `matrix_inbound_calls.py` event/admission/receipt and `voice/matrix_call_answer_worker.py`; provider matrix-nio[e2e], LiveKit and crypto modules. | Keep E2EE, exact caller/callee/room membership, owner-only inbound assistant, existing server-controlled transport route, store-generation fence, and actual PCM-backed terminal receipt. Provider SDK process may remain narrow until supported native transport. |
| DION calls | Go `tools/dion-call-helper/{main,upstream}.go` and `internal/dioncall/lifecycle.go`; Python `dion_calls.py` owns per-call subprocess/lifecycle. | Go helper is an isolated VP8 data tunnel, not ordinary speech or meeting access. Retain access-only token + private pipe, no token in argv/logs, no shared-room join or participant kick. A native supervisor can own the helper without rewriting it. |
| Recording / archive | Python `voice/agentcall_recording.py`, `voice/agentcall_recording_transcribe.py`, `agentcall_archive_ingress.py`, `call_audio.py`; already Rust `tools/userio-archive-intake/src/{files,receive,wire,mount}.rs` for prepare/receive, bounded members/hashes, atomic durable claim/install and mount validation. Python `agentcall_archive_bridge.py` and `agentcall_archive_push.py` are narrow native transport / DB authorization adapters. | Extend existing Rust intake, not a competing archive service. Keep canonical authorization `agentcall_archive_ownership.py`, native push receiver, historical receipt compatibility, read-only originals, stable inbox projection and protected recording access. |
| STT / voice models | Python `voice/stt_provider.py`, `agentcall_phone_tts.py`, `agentcall_fast_agent_worker.py`, `agentcall_fast_agent_voice_hooks.py`, `agentcall_fast_agent_fallback.py`; portable voice pins in `deploy/containers/requirements-portable-voice.txt`. | Models, licensed/native SDKs, GigaAM/Whisper and existing FastAgent/TTS processes are external capability adapters. Migrate orchestration; do not replace inference, voice preferences, access policy, user data or model assets merely because Python. No additional GPU job or model load. |
| Telemost meetings | Python `telemost/{meetings,client,worker,transport}.py`, auth + recording tokens, live/final transcription and remote worker IPC. | Retain authorized recorder/signalling implementation, explicit user confirmation, exact meeting URL/identity, same-request lookup and bounded owner readback. Meeting and phone calls must not silently route into one another. |

Do not mark existing Rust/Go helpers, narrow stable provider protocol wrappers, pure identity/projection functions, scope/access checks, cryptographic bindings, terminal receipts or existing authorized operator configuration for deletion. NoticePlace owns incident policy, Exmanager owns its secretary dialogue. Their safety/permission boundaries remain; only the direct UserIO runtime dispatch migrates.

## Shared contract and one owner

Use the language-neutral account registry and wire contract in `docs/connector-contract-v1.md` and `src/universal_userio/connector_contract.py`. Core team owns registration/schema and public dispatch. Do not fork a second operation catalog or route by caller-submitted endpoint. Current public compatibility surface stays: `userio.calls.{telegram,matrix,dion}.{start,get,stop}`, `userio.meetings.telemost.{start,get,stop}`, phone gateway and owned call-audio HTTP paths. Register actual supported operations and bind provider capabilities to the same authenticated tenant/account; unsupported media types are reported unsupported, not routed through another account. Current direct branches in `mcp_dispatch.py` and `http_api.py` become thin delegators only after contract parity; this plan does not edit them.

Proposed lifecycle requirements for the core contract owner:

- Immutable intent binds tenant, account, channel, exact recipient/room, request_id, admission_id, call_id, consent/purpose and server-approved context. Repeated same intent returns the same receipt; mismatched request identity conflicts before any provider effect.
- Claim before originate/join/answer or recording start; return an explicit pre-effect refusal vs an accepted provider receipt vs unknown. An accepted setup is not proof of answer, media receipt or remote departure. Query the exact original native receipt/event, not a title, guessed peer or recent arbitrary call. Retry only after authoritative absence for the same stable identity when the provider supports it. An unobservable call outcome stays protected against a duplicate.
- Stop/leave/hangup targets only the original owned call/meeting ID, may read counter-state and never starts another call. Answer requires exact inbound receipt and account/room membership; consume duplicate inbound events without a second answer. Preserve monotonic sequence/cursor, explicit terminal result and local-vs-provider teardown distinction. Unknown or absent route never falls through to a different provider or owner.
- Keep provider-specific transport events/credentials in private bounded pipes/sockets. PCM frame boundaries and negotiated rate are explicit, not unbounded JSON or implicit resampling. Preserve physical PSTN AudioSocket and Matrix 48k/20ms versus 8k/20ms conversion; existing deployed protocol pins and crypto checks must pass. No secrets in command line, log, receipt or archive.
- One active authorized call/voice transport in the existing gateway; shared finite resource lease and account/key fence across native/Python compatibility adapters. No dual writer, no speculative second session, no broad ACL or live load increase. The native recorder owns its exact call path; one owner per archive/publication claim and one transcription job identity.
- Preserve atomic archived-file install, complete manifest + COMPLETE transcription marker, two equal/s16 mono tracks at the asserted rate, UUID/account/peer and actual content hashes, old receipt/claim compatibility, no collision overwrite and no deleted-message resurrection. Stable inbox publication remains core-owned; disk reserve, max bytes, scan limits and strict path/mount checks must not regress.

## Phone-call acceptance cases for the Rust owner

Derived from the synthetic tests of retired draft PRs #72 and #74 (their Python
code is not merged). These cases are acceptance criteria for the durable phone
call owner, not a live-provider test plan: synthetic only, no real call, no
credentials, no user data.

### Admission and identity (PR #72 `test_phone_admission.py`)

Sources: A1 `test_rejected_intent_leaves_no_admission`; A2
`test_durable_request_identity_no_replay_after_restart`; A3
`test_multiple_ledger_instances_admit_at_most_once`; A4
`test_owned_get_and_stop_fail_closed_when_provider_lacks_contract`; A5
`test_corrupt_or_unprivate_receipt_is_not_overwritten`; A6
`test_ledger_never_follows_directory_or_receipt_symlinks`; A7
`test_typed_provider_result_cannot_cross_owner_scope_or_invent_completion`; A8
`test_typed_provider_receipt_is_redacted_and_reconciles_same_call`; A9
`test_ambiguous_directory_fsync_failure_never_creates_second_reservation`.

| ID | Start state | Event | Expected result | Forbidden result |
|---|---|---|---|---|
| A1 | Protected owner/account/target binding; empty private ledger | Start with invalid consent (false or non-boolean), foreign owner/account/target, non-canonical target, malformed or short request ID, blank purpose, or out-of-range/non-integer duration | Refuse before any admission artifact or provider contact | Creating a reservation or file, normalizing/falling back to another owner/target, contacting the provider |
| A2 | Durable reservation exists; receipt is owner-private and holds only hashed intent, no target/text | Process restart, then repeat same intent; separately reuse request ID with changed purpose or foreign owner | Same intent returns the same call/admission identity, creates no second reservation and never dispatches; changed intent conflicts before any effect; receipt stays private and redacted | New call ID or reservation, provider dispatch, overwriting the receipt, target/text/secret in receipt |
| A3 | Empty private ledger | 12 concurrent starts from 6 separate ledger instances with same binding and intent | Exactly one reservation and one call/admission ID; one ledger record; all callers see the same identity | More than one reservation or ID, lost update, partial/corrupt record |
| A4 | Reservation exists; no verified owned provider stop contract | Foreign owner reads/stops; owner stops | Foreign requests look not found/refused; owner stop is refused as transport unavailable/unsupported; stored receipt unchanged; no effect | Revealing the receipt to a foreign owner, global or unrelated hangup, starting a call, mutating the receipt |
| A5 | Existing reservation record | Record is corrupted or its permissions are broader than owner-private | Fail closed on reserve/get; corrupt bytes stay untouched | Repairing/overwriting the record, returning success, dispatching a call |
| A6 | Ledger directory or receipt path replaced by symlink to an external directory/file | Open ledger, reserve, read | Refuse the symlink; never follow it or read/write the target | Following the link, reading external content, writing outside the ledger, dispatching a call |
| A7 | Original reservation and intent | Provider evidence has wrong admission ID, foreign owner/account/target, invalid provider UUID, active/ringing state with no contact or invented end, terminal state not ended, or unknown/not_admitted state with invented end/contact | Reject as invalid/refused; project no receipt and advance no state | Accepting another owner/scope, treating unknown/not_admitted as terminal or contacted, treating active as ended |
| A8 | Reservation exists; provider evidence matches admission, owner, account, target and provider UUID | Validate active; validate stopped with same UUID; change UUID; validate unknown without contact; validate not_admitted without UUID/contact | Matching active is accepted non-ended; matching stopped is accepted ended; changed UUID conflicts; unknown is non-terminal; not_admitted proves no contact and no UUID; returned receipt omits the target | Accepting changed UUID, exposing the recipient target, marking unknown ended, accepting not_admitted as contacted |
| A9 | Empty ledger | First reserve fails on directory fsync after record publication; restart and replay same intent | First attempt errors; replay finds the existing same call identity, creates no second reservation, reports unknown/uncontacted and never dispatches | Second reservation or new call ID, automatic redial, overwrite |

### Typed provider boundary (PR #72 `test_phone_voice_contract.py`)

Sources: B1 `test_typed_start_get_stop_over_unix_stream_no_redial`; B2
`test_ambiguous_start_and_stop_reconcile_without_replaying`; B3
`test_changed_provider_id_never_authorizes_stop`; B4
`test_concurrent_duplicate_starts_and_stops_are_one_effect_each`; B5
`test_wrong_scope_unknown_transport_and_nonexistent_get_never_dispatch`; B6
`test_provider_already_owns_admission_even_if_local_ledger_empty`; B7
`test_unknown_provider_preflight_does_not_dispatch`.

| ID | Start state | Event | Expected result | Forbidden result |
|---|---|---|---|---|
| B1 | Valid binding and intent; private ledger; owned synthetic provider on a private bounded Unix stream/socketpair | Start; reopen process; repeat start; get; stop; repeat stop | One start effect returns active; reopened repeat start returns identical receipt with no second start; get matches; one stop effect returns stopped/ended; repeat stop returns same terminal receipt with no second stop; no target on the wire | Redial or second stop, new identity, target leak, another call |
| B2 | Provider start and stop may dispatch then raise timeout/unknown | Start times out; restart and repeat start; stop times out; repeat stop after exact terminal read | First start returns unknown with no automatic retry; repeat start reconciles the exact original provider receipt as active without second start; ambiguous stop returns unknown; after exact stopped evidence repeat stop reconciles stopped without second stop | Re-dispatch on unknown, invent active/stopped without exact provider evidence, second start or stop effect |
| B3 | Active call with a known provider UUID | Provider returns same admission with a different provider UUID; get, then stop | Both report unknown/mismatch; no stop and no start effect | Stopping the changed UUID, starting a replacement, inventing terminal state |
| B4 | Shared private ledger and one provider | 10 concurrent starts of same intent, then 10 concurrent stops of same call | Exactly one start and one stop effect; same identity in all answers | More than one start or stop, dual call/lease, lost reservation |
| B5 | Valid binding; empty ledger or unsupported/absent provider; wrong-account intent; unknown action | Start with foreign account; get/stop before reservation; unsupported legacy action; start with no owned provider | Foreign scope refused; absent get/stop not found; unsupported action rejected; missing provider refused as unavailable; no ledger artifact; zero provider effects | Provisioning a binding, falling back to another account/provider or legacy prepare, creating a call |
| B6 | Local admission ledger empty; provider of record has a valid active receipt for the exact original admission/owner/account/target and provider UUID | Start same intent | Reconcile the exact provider receipt as active and persist its binding; no originate effect | Redialing because local ledger is empty, discarding exact evidence, reporting not_admitted |
| B7 | Admission exists; provider preflight/read raises connection error or returns no authoritative read | Start twice | Both return unknown; no originate effect; reservation stays protected | Dispatching on unavailable preflight, creating a second reservation, reporting active or not_admitted |

### Voice-side owned provider lifecycle (PR #74 `test_owned_asterisk_phone.py`)

Sources: C1 `test_persisted_stable_id_before_originate_and_cli_success_not_completion`;
C2 `test_uncertain_originate_and_wrong_id_never_replay`; C3
`test_lifecycle_requires_exact_id_and_terminal_persists`; C4
`test_stop_failure_no_match_and_timeout_are_uncertain_and_not_replayed`; C5
`test_owner_gate_and_foreign_binding_fail_closed`; C6
`test_concurrent_reservation_single_originate_and_stop`; C7
`test_orphaned_terminal_marker_never_proves_not_admitted_or_replays`; C8
`test_full_private_facade_through_synthetic_process_and_socketpair`; C9
`test_missing_voice_ledger_but_provider_has_lifecycle_cannot_redial`; C10
`test_unavailable_lifecycle_preflight_cannot_originate`.

B6 and C9 are different layers: B6 adopts a validated typed provider receipt
for the exact original admission, while C9 refuses to redial when the owned
voice ledger is missing even though the provider reports same-ID lifecycle;
neither may create a duplicate call.

| ID | Start state | Event | Expected result | Forbidden result |
|---|---|---|---|---|
| C1 | Valid binding/intent; exclusive owner lease held; fresh voice-side private ledger; effect CLI returns success but no lifecycle event yet | Get before start; start observes persisted identity during originate; restart and repeat start | Before start is not_admitted; stable admission/provider ID is durably written before originate; CLI exit code is not lifecycle evidence so result is unknown/not ended; repeat start returns same receipt with one originate | Originating before durable record, treating exit 0 as answered/completed, second originate after restart |
| C2 | Fresh voice ledger; lease held; originate raises timeout after possible dispatch | Start; restart and repeat start; start with unrelated random admission ID | Unknown/not ended; repeat returns same unknown with one originate; mismatched ID refused before effect | Replaying on timeout, originating under wrong ID, accepting a different identity |
| C3 | Call admitted and originated | Observe terminal for wrong UUID; then exact UUID ringing, active, completed, then late active after restart; stop completed call | Wrong UUID is ignored/unknown; exact ringing then active; completed is terminal/ended and stays frozen across restart; stop of terminal returns completed with no hangup | Adopting another call's evidence, regressing terminal to active, hanging up again, inventing end without exact event |
| C4 | Active admitted call; hangup returns false/no-match or raises timeout while provider lifecycle stays active; later exact stopped event | Stop; restart and repeat stop; later get | Failed/ambiguous local hangup yields unknown not ended; repeat stop does not reissue hangup and stays unknown; exact stopped event makes get report stopped/ended | Treating failed CLI/no-match/timeout/success as terminal, second hangup, starting another call |
| C5 | Voice ledger and provider effects; owner lease absent then present; foreign binding target and wrong provider UUID requests | Get/start while lease absent; get after lease present; get with foreign binding; stop with wrong UUID | Lease-absent start is an explicit pre-effect refusal; no originate or stop without lease; empty ledger get is not_admitted once lease held; foreign binding/UUID refused | Dispatching without exclusive owner, accepting foreign scope/UUID, mutating state, global hangup |
| C6 | Fresh voice ledger; lease held; active call | 12 concurrent starts of same ID; then 12 concurrent stops of same ID/UUID | Exactly one originate and one hangup; consistent identity and state | More than one originate or stop, lost reservation race |
| C7 | Originated call; exact completed observed and terminal marker saved; then reservation file lost while terminal marker remains | Reopen; get; start same intent | Without the reservation, orphaned terminal marker yields unknown (not not_admitted, not terminal, not active); no originate | Treating marker as absent call, redialing, claiming terminal completion from orphan marker |
| C8 | Full typed facade and provider adapter over private socketpair, child process stand-in for originate/hangup | Start; repeat start; get active; stop twice with failed/ambiguous hangup; get after exact stopped event | Start persists ID before child, returns unknown/not ended with provider ID despite exit 0; repeat start identical with one originate; exact event yields active; stop unknown/not ended with one hangup; exact stopped event yields stopped | Redial or second hangup, trusting child exit code, target leak, continuing after unknown |
| C9 | Voice ledger missing/empty; provider reports exact same-ID active lifecycle | Get; start | Both report unknown because local ownership/claim continuity is unproved; no originate | Treating missing ledger as not_admitted/absent, redialing, claiming active without owned ledger |
| C10 | Fresh voice ledger; lifecycle observation raises connection error/unavailable | Get; start; repeat start | Unknown; no originate; no blind retry | Dispatch when observation is unavailable, report not_admitted, invent terminal state |

### Owner question calls (noticeplace.question.v1)

Placement: the dial boundary stays in the existing phone gateway (one voice
transport owner, see "Shared contract and one owner"), so the question route is
Python next to the fenced-v1 incident routes and reuses their expected-binding
check and machine bearer. The pure part (`question_call_core.py`: admission
parsing, stable call id, dialogue step function, receipt) is the piece the
native runtime owner ports at milestone 9; the SQLite ledger and adapter glue
(`question_phone_route.py`) are the I/O shell. Off by default
(`USERIO_QUESTION_PHONE_ENABLED`), constrained by the configured owner contact
hours before admission and again before dialing, and readiness stays false until a gateway
adapter is attached, so Notice Place keeps refusing with
`userio_missing_dial_deadline_and_confirmed_answer` until then.

Cases taken as tests in `tests/test_question_phone_route.py`: A1 (refusal
leaves no row), A2 (repeat and restart return the same call id; any change of
account, destination, actor, generation, deadline or words conflicts), A3/B4/C6
(six ledger instances, one dial), A7 (unrecognised provider result is unknown),
A9/C1/C2 (crash or exception after originate reads unknown and never redials),
B2 (unknown is not retried). Not applicable here: A4/A5/A6 (no file ledger or
stop route), B6/C9 (no provider-side lifecycle read yet), C3/C4 (no hangup
route).

Production adapter: `question_phone_gateway.GatewayAdapter` talks to the one
AgentCall gateway over its existing control socket (`question_call`,
`question_call_probe`); the gateway side is `voice/agentcall_question_call.py`,
wired into `CallController` (same `channel originate ... AudioSocket` and the
same AudioSocket listener as incident calls, existing speech output and
recogniser). The gateway refuses a late originate with its own clock; a failed
originate is unknown; no AudioSocket within the ring window is no_answer and a
later one is hung up. Readiness is true only when the gateway reports it is
enabled, has a target and the line is registered. Two switches, both off by
default: `USERIO_QUESTION_PHONE_ENABLED=1` (API, plus optional
`USERIO_QUESTION_PHONE_GATEWAY_SOCKET`) and `AGENTCALL_QUESTION_CALLS=1` with
`AGENTCALL_QUESTION_TARGET_REF` (gateway; the number stays its configured
outbound target). Wire-level tests with a fake Asterisk:
`tests/test_question_phone_gateway.py`. Not rolled out.

### Dropped assertions contradicted by this contract

- PR #72 `test_durable_request_identity_no_replay_after_restart`: the exact
  `status="reserved"` answer and the later flip to `status="unknown"` for the
  same intent are dropped. This contract gives pre-effect refusal, accepted
  provider receipt or unknown outcomes and requires repeated same intent to
  return the same receipt. The stable identity, no-second-reservation and
  mismatch-conflict parts remain as case A2.
- PR #74 `test_owner_gate_and_foreign_binding_fail_closed`: the assertion that
  `start` answers `unknown` when the exclusive owner lease is absent is
  dropped. This contract requires an explicit pre-effect refusal. The
  no-originate/no-stop and foreign-scope refusals remain as case C5.

## Ordered retirement milestones

Dates are the hard source retirement deadlines, all in 2027, after the core common-routing gate on January 24. Implement and integrate earlier; the scanner blocks overdue code, not a command to delete it without working replacement. Keep public behavior and wire/receipt readers backwards compatible.

1. **Jan 31, archive intake and relocation.** Replace `SSHArchives`, `LocalArchives`, `ArchiveIngress._import_one` in `agentcall_archive_ingress.py` via the existing `tools/userio-archive-intake` native prepare/receive library and registered read-only source adapters. Preserve local and existing authorized SSH source workflows (not an extra daemon/identity), actual phone vs native Matrix ownership, legacy receipts, malformed-item continuation, permanent error dedup and cheap repair detection, second pass zero copies/publishes. Source transfer cannot touch source files, overwrite a collision, delete old archives or infer an unbound account. Keep wrapper/DB publication scope separate. Test native `tools/userio-archive-intake/tests/contracts.rs`, `tests/test_agentcall_archive_{ingress,mount,push,readback}.py`: mixed valid Matrix/broken/phone, missing account, altered hashes, symlink, malformed WAV, interrupted checkpoint/publish, disk reserve and unchanged originals.

2. **Feb 7, recorder.** Extract old Python `CallRecorder` in `voice/agentcall_recording.py` into native incremental two-track writer with explicit PCM/timebase, resource admission, private dir/fd handling and existing manifest contract. Preserve complete=false on failed/interrupted recording, equal final padded track frames, mono/s16/header validation and durable atomic marker only after close. No retroactive recording fabrication; retain physical PSTN key flow and user permissions. Test `tests/test_voice_engine_recording.py`, `test_call_audio.py`, replay synthetic 8k/48k PCM, zero-length/bad rates, process death between header finalization and completion, disk exhaustion and dual-writer lock. Validate byte-for-byte metadata/WAV semantics with golden fixtures, not a call.

3. **Feb 14, transcription jobs.** Move `submit_transcription` and `transcribe_manifest` in `voice/agentcall_recording_transcribe.py` to native durable job claim/timeline runner using provider-owned STT adapter. Exact owner/call/track identity, checkpoints and error state; unknown response reconciles or remains protected, never starts a duplicate model load or retranscribes already verified segments. Existing provider config and GigaAM/Whisper routes stay. Test `tests/test_stt_provider_compatibility.py`, `test_voice_engine_recording.py`, synthetic silent PCM, chunk overlap, timestamps, malformed transcript, interrupted/final job, same job retry/restart; no paid or live inference.

4. **Feb 21, archive read and event intake / DION supervisor.** Replace old Python `call_audio._recording` structural WAV/manifest reader with native validator, keeping `recording` tenant ownership and media endpoints as core boundary. Replace `agentcall_ingress.run_forever` fixed publisher orchestration by registered account call-event adapter, retain strict redaction and stable event keys. Port `DionCalls._run` subprocess owner to common Rust supervisor without rewriting Go helper, changing token routes or broadening membership. Test `test_call_audio.py`, `test_agentcall_archive_readback.py`, `test_agentcall_ingress.py`, `test_dion_calls.py`, `test_dion_call_refresh.py`, Go `internal/dioncall/lifecycle_test.go`, `tools/dion-call-helper/{main_test,upstream_test}.go`: exact owner/receipt, inaccessible account, token expiry with returned same room, unknown join no duplicate, isolated room only, no real participant.

5. **Feb 28, Telegram common lifecycle.** Move old `TelegramCalls._call` loop in `telegram_calls.py` and direct account-owned route selection into registered call connector and native supervisor. Keep durable claim and generation/closure proof already in Python until equivalent ownership atomics pass. Adopt existing native account owner or current authorized relay under the same lock, without new session or login. Test `test_telegram_calls.py`, `test_telegram_call_transport.py`, `test_voice_engine_telegram_gate.py`, `test_voice_drain_handoff.py`, and the account connector's existing verified ownership fixtures. Mock RPC event/receipt, exact target, stop-before-answer/DH, dropped ACK, duplicate request and process restart. No Telegram call.

6. **Mar 7, Matrix outbound and inbound events.** Replace old `MatrixCalls._call` and `MatrixInboundCallWorker.run` orchestration with common lifecycle + registered Matrix call-event capability. Keep Matrix SDK transport adapter until E2EE/RTC parity, exact participant membership/homeserver/account/owner pair, generation fence and native PCM capture proof; no broad rooms or fake transcripts. Test `tests/test_matrix_calls.py`, `test_matrix_inbound_calls.py`, `test_matrix_call_answer_worker.py`, `test_matrix_call_answer_encryption.py`, `test_matrix_voice_recipient.py`, `test_matrix_fenced_generation.py`, `test_matrix_request_closure.py`, `test_voice_engine_matrix_gate.py`, `test_voice_dot.py`; existing isolated synthetic media and terminal-receipt CI fixture, no real Matrix call or private transcript.

7. **Mar 14, Telemost recording.** Replace old `Meetings._remote` local/SSH direct dispatch and `Meetings._transcribe_live` Python job loop via registered meeting recorder and native lifecycle/transcription supervisor, preserving `_lookup` and exact ID reconciliation semantics, explicit consent, token route and partial/final track ordering. Test `test_telemost.py`, `test_telemost_reconciliation.py`, `test_telemost_signaling.py`, `test_meeting_recording_tokens.py`; synthetic private worker get/lookup, lost ACK, absent proof, restart, duplicate identity, chunk offsets and archive. Do not join real meeting.

8. **Mar 21, media session supervisor.** Replace legacy worker orchestration at `telegram_call_worker.run` with common native session supervisor. Existing ntgcalls media ABI stays behind bounded worker IPC until exact native transport proven; likewise Matrix SDK and Asterisk external protocols remain narrow adapters. Test `test_telegram_call_transport.py`, `test_voice_engine_telegram_gate.py`, `test_voice_no_silence.py`, `test_voice_warm_before_dial.py`, `test_voice_answer_first.py`, `test_voice_turn_deadline.py`, `test_voice_engine_turn_timing_regression.py`; synthetic media/slow pipe/backpressure, stop and teardown, no audio drop or receipt misattribution.

9. **Mar 28–31, final voice runtime owner.** Retire old Python `CallController` lifecycle implementation (Mar 28) and `agentcall_realtime_bridge.run` monolithic gateway listener/process owner (Mar 31), after the preceding channels pass parity. Native runtime owns admission, state machine, per-call lease, socket readiness, shared worker limits, input/output frame clock and teardown. Keep thin compatibility wrappers, registered provider/model adapters and exact authorized secretary/Dot behavior. Do not delete policy implementation until code/tests move, nor reimplement model inference or product dialogue outside its owner. Acceptance suite: `test_voice_access.py`, `test_voice_owner_incoming.py`, `test_voice_incoming_host_contract.py`, `test_voice_incoming_socket_gid.py`, `test_voice_worker_host_settings.py`, `test_voice_entrypoint_identity.py`, `test_voice_first_handoff.py`, `test_voice_provider_fallback.py`, `test_voice_scoped_incidents.py`, `test_voice_qa_scope.py`, `test_voice_unsettled_notice.py`, `test_noticeplace_voice_context_api.py`, `test_secretary_{chat_projection,reply_context,sdk_tunnel}.py`, `test_portable_voice_release.py`. Integrated synthetic interleaving: concurrent call attempts, stop during prepare, process restart, incoming owner vs unrelated caller, media timeout, fenced generation change, stale original ID and exact terminal proof. No provider actions.

Dates do not grant removal of unmarked SDKs, helper codecs, operating-system services or data. Any surviving compatibility wrapper must be only the registered contract's narrow adapter, not an independent authorization, queue, account owner or fallback dispatcher. Review remaining old runtime entrypoints against this plan before final removal.

## CI, isolation and rollout

- A small pure synthetic regression test reproduces each replacement gap first. Collect exact original SHA, RED assertion (not transport outage), candidate SHA and GREEN evidence. One integration branch/PR for this contract; heavy Rust/voice builds, cross-transport and portable image/ABI checks run once for exact integrated candidate in hosted CI. Do not compile heavy workloads or start native media/Whisper/GPU processes on a busy server. Existing CI such as `agentcall-archive-push.yml`, `isolated-matrix-media.yml`, `matrix-terminal-receipt.yml`, `telegram-rust-connector.yml`, and public portable image tests is the basis; no test-only call to real provider.
- Preserve current service budgets, one transport/worker owner, account fences, call asset roots and private configuration. Cross-language deterministic fixtures must verify old/new wire and old persisted data readback, not copy production data into tests. Real-provider credentials, live rooms/calls, customer recordings, private transcripts and operator-only files remain out of scope.
- Migration sequence: deploy additive versioned readers/contracts first; compare synthetic/authorized read-only receipts without initiating a call. At separately authorized cutover acquire existing provider account/session and voice transport leases; stop accepting new jobs on old runtime and drain active calls/recordings/jobs. Do not kill active call or restart cluster/Chrome. Reconcile all pending/unknown receipts; transfer exclusive ownership only after old owner stops. Start new registered runtime with same account/storage bindings; no dual write/answer or second provider client.
- Rollback retains previous exact package/image, old wire readers, existing paths, data format and receipts; route only new work back after new owner is drained/fenced. Do not replay old accepted/unknown calls, overwrite any recording or reintroduce a removed unsafe fallback. If parity is not proven on deadline the gate fails; escalate specific missing proof and remediate, never delete data or waive gate for a date.
- This document and comments authorize no live rollout, external communications, model downloads, permission changes, additional infrastructure or rewrite of DION/Matrix/Telegram/Asterisk provider protocols.
