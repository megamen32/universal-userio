# Public image build dependency closure

The public clone has four distinct smoke checks, but they do not have four
independent runtime closures. Dockerfile currently defines:

- `backend`: native Telegram, OCR, DION and archive helper/Rust ABI3, the
  Python source tree and requirements, WhatsApp connector and Matrix bridge.
- `voice`: **FROM backend AS voice**, plus espeak/ffmpeg, legacy SDK, Torch,
  TTS and ntgcalls. A change to backend or shared Rust is a voice image change.
  Its public smoke deliberately checks the same actual API and native helpers.
- `portable-voice`: separate Python base, but copies the complete `src`,
  `scripts` and package manifest, plus portable requirements and Asterisk client.
- `frontend`: tracked static tree and frontend nginx configuration. The
  static tree is also copied by the Python targets.

The per-target selector only makes an exception for verified PR Git changes
that are disjoint from a target. For example Rust ABI3-only changes still
build backend and voice, but not frontend or portable-voice. Frontend nginx
configuration alone builds frontend. All source changes remain visible in the
three Python images, all main/manual/other full runs retain four builds, and
unknown inputs or changed Dockerfile/context fingerprint select every target.
The ordinary Python and web gates and real per-image build/smoke commands are
unchanged. No deployment or private package publication is part of this policy.

Future separation: extract and test the voice worker's actual import/IPC/runtime
dependency closure independently of the backend API container. Replace the
legacy inheritance only after the voice worker is runnable with its own locked
package and unchanged call/recording/transcription/lease semantics, with a
separate exact-release artifact and synthetic and hosted acceptance showing no
backend deliverable must be rebuilt for voice-only edits or vice versa. The
portable voice package requires the same closure work before narrowing COPY
src/scripts. Keep the old image and rollback route until those proofs exist;
do not remove a working runtime just to obtain a faster check.
