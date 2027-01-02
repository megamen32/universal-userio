# Isolated Matrix media acceptance (not deployed)

This is a **test-only** disposable harness, not a production deployment or an
alternative calling product. See [the owner rules](../../../AGENTS.md) and
[communications architecture](../../../docs/COMMUNICATIONS-ARCHITECTURE.md).
It must never be connected to the owner's account, phone, SIP, S21 or the real
voice socket. It does not repair production socket forwarding.

## Offline checks

From the repository root:

```sh
python -m unittest discover -s tests -p test_isolated_matrix_media.py
```

The fixture checks distinct received PCM signatures (not just frame bytes),
identity, room, namespace and OpenID grant boundaries, and the manifest's
network and host isolation. All test signals are nonmusical synthetic transport
probes. No test audio, credentials or conversations are published.

## Hosted one-shot image and media qualification

The public `Isolated Matrix media QA` workflow runs on the exact reviewed
PR head (or exact manual-dispatch commit), not a moving branch checkout.
It builds the production Dockerfile's locked `native-core-wheel` stage from the
same reviewed checkout, installs that actual ABI3 wheel in the QA image using
the production installed-package check, verifies the source label, and uploads **only**
a Docker-loadable zstd image archive and image receipt (source SHA/tree,
immutable image ID, image archive SHA-256) before any runtime data exists.
The same image ID is then launched in the disposable hosted Docker stand.

The stand uses one internal bridge with isolated gateway mode, no default
route, no published ports or host network, and one shared network namespace.
All containers use UID/GID 10001, read-only roots, no capabilities or
privilege escalation, and a single 128-MiB tmpfs scratch volume held open
by a dedicated anchor. The only service images are the pinned Synapse
and LiveKit versions in the K3s manifest. No host binds, Docker socket,
production credentials, or real accounts are mounted. Network restrictions
must not be waived if the hosted runner cannot support them.

Before the call, the creator reads the actual disposable room power event,
clones its existing per-event map and grants only the MatrixRTC member state
event level 0. Both synthetic members must read back the full exact expected
power policy; the non-creator must receive a real 403 for an unrelated state
event. The room remains private, nonfederated and restricted to the exact pair.
All these preflight checks must pass before the single call admission.

Before contacting the synthetic services, the runtime repeats the isolated
installed-package check. Missing or invalid native ABI fails before admission
without selecting a Python fallback. The runner executes exactly one existing synthetic scenario, including
same-request replay and hang-up checks. Only a whitelisted JSON receipt
is uploaded separately from the pre-run image. An error reports only a
fixed phase/method/route template, HTTP status and recognized Matrix errcode
if present, never the URL, query string, response body, headers or identities.
The receipt also includes only fixed internal failure codes, last observed
call status and known error class, observed answer/audio/recognition booleans,
and allowlisted worker event/phase/error classes. No call record, worker log,
message, transcript, or identifiers are emitted. An unobserved flag is not
proof that the corresponding effect did not occur.
A bounded scratch marker records whether the single start was not attempted,
attempted with unknown outcome, accepted or completed; it is written before
the dispatch and advanced only on exact receipts. The host reads only this
marker from scratch, not other generated files, and requires agreement for
a verified result. Raw service logs, tokens, generated databases, PCM and
transcripts are never uploaded. A failed or
uncertain scenario is a FAIL; do not rerun the same workflow attempt or
dispatch another call to mask it. Read the sanitized receipt, correct the
cause in source and review before any new attempt. Cleanup is limited to
the attempt's unique labeled disposable Docker resources. A hosted PASS
does **not** establish K3s CNI isolation or authorize cluster activation.

## Operator prerequisites, only after the K3s owner approves

- Use a new, empty `userio-qa` namespace (never reuse an existing namespace).
- Require K3s/Kubernetes with native sidecar init containers (v1.29+ feature
  enabled), a CNI that enforces NetworkPolicy, and a node approved for this QA.
  Verify the deny-all policy is enforced before running the Job. Do not waive
  policy, host isolation or network restrictions to get a pass.
- Build the QA-only image from the reviewed checkout. The package pins match
  the repository's existing container constraints. Record the source commit,
  image IDs/digests and the pinned Synapse 1.167.1/LiveKit 1.9.12 images on the
  approved node. Load the exact QA image there under the local tag in the
  manifest (or use its immutable digest). The Docker build is not a production
  image build, and the manifest intentionally contains no registry credentials.

```sh
# On an approved build host, from the reviewed checkout:
bash tests/manual/isolated_matrix_media/build_image.sh
```

`k3s.json` describes the namespace, deny-all ingress/egress policy and bounded
one-shot Job, with a scratch emptyDir shared only by its pod. **Do not blindly
apply the List to a shared cluster**: the operator must first establish the
new namespace and policy and confirm isolation, then create the Job with an
approved node selector and verified image. There are no Services, host mounts,
port mappings, ServiceAccount tokens, privilege escalation, TURN/STUN URLs,
or federation. The listener and auth endpoints are loopback-only; SFU ICE
uses the same pod IP. No production service is needed. Synapse and LiveKit use
fresh secrets in the emptyDir, mode 0600; no caller can supply a phone or external
homeserver. The QA runner keeps bot access tokens in memory except for the
ordinary test-only UserIO vault inside that same volume. No secret values are
logged or committed.

## Acceptance and evidence

The test uses the real UserIO dispatcher and `MatrixCalls.start/get/stop`, a
private per-run Unix socket, actual Synapse registration for two new synthetic
accounts, a private non-federated room with exactly those members, real ring and
fresh MatrixRTC answer, the unmodified `matrix_call_worker.run`, and actual
LiveKit publish/subscribe. It replaces only the conversational engine with
fixed PCM framing over the same production writer/reader seam; the small local
SFU token issuer verifies OpenID with the isolated homeserver and grants only
the exact room and device. This is **media transport acceptance**, not speech
recognition, AI conversation, E2EE or physical telephone acceptance.

The caller reads probe B from the worker's received PCM, and B recognizes
probe A, each using independent frequency signatures, not silence or raw byte
counts. A PASS requires an answered completed call, both recognized signals,
actual nonzero recorded PCM, same request receipt on replay and no remaining
call membership state. The runner prints one sanitized JSON result. Failure or
uncertain status is a FAIL; do not start a second call to paper over it. Read
only the existing receipt and logs. Job backoff is zero. After preserving only
the sanitized evidence, ask the owner/cluster operator to clean up **only** this
new QA namespace. The source change itself never creates or deletes anything in
K3s.

## Recorded operator evidence (2026-12-25)

The hosted isolated run [51800320307](https://github.com/megamen32/universal-userio/actions/runs/51800320307)
on source `0c714ac93333a9ca327340787466c697c353c6dc` passed the
synthetic duplex-media, terminal receipt and cleanup checks. This is not
evidence of K3s network policy enforcement.

The K3s operator reported two distinct attempts using the reviewed synthetic
image on an approved node:

- The strict, default AppArmor profile failed at hang-up: the container's
  signal to its own child process returned EACCES, including SIGTERM.
  The operator reported working sound; the terminal acceptance failed.
- In a separate attempt, the media-check container alone used an explicit
  Unconfined AppArmor profile. The operator reported PASS: answered and
  completed, both independent PCM probes recognized, 134400 caller and
  96000 recipient PCM bytes, the same request ID, cleared call membership,
  exact pair and RTC power policy verified, unrelated state denied, and zero
  physical calls. The isolated namespace was then removed.

The operator reported an emptyDir only and no host mounts, with deny-all
NetworkPolicy installed before the Job. Enforcement by the cluster network
plugin was not independently tested. These results do not qualify the unchanged
strict manifest, authorize an AppArmor exception, or qualify production
calling. Keep the strict manifest unchanged; address the signal-handling
compatibility and verify policy enforcement before claiming strict K3s
acceptance. Do not retry an uncertain call to obtain a better result.

A prior direct cloud attempt reached real Synapse but LiveKit startup was
denied by sandbox networking (`netlinkrib` operation not permitted; Unix
socket creation also denied). Do not bypass those restrictions. Run only on
an expressly approved isolated node.
