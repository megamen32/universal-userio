# Speech recognition and attachment OCR

Applies to [UserIO PR #66](https://github.com/megamen32/universal-userio/pull/66).
These are process settings, not a deployment. Configure each participating
process, including the Telegram connector and the voice worker.

## Choose one transcription endpoint

```dotenv
USERIO_STT_BACKEND=local
USERIO_STT_URL=http://127.0.0.1:8000/v1/audio/transcriptions
USERIO_STT_MODEL=gigaam-v3
```

| Backend | What must be running |
| --- | --- |
| `local` | A separately installed model server on loopback. UserIO does not start a model binary. |
| `http` | An independently configured Whisper-compatible HTTP(S) provider. No mesh membership or owner services required. |
| `mesh-core` | An authorized loopback HTTP gateway bound to the transcription workload. The gateway handles worker selection. UserIO never calls meshd for compute. |

All three use multipart POST to the **full URL**. Set `USERIO_STT_API_KEY`
through the process secret store when required. Explicit backends require a
URL and do not invoke the legacy key helper. `USERIO_WHISPER_URL`,
`USERIO_WHISPER_MODEL` and `USERIO_WHISPER_API_KEY` are fallback aliases for
the corresponding shared settings. The default model is `whisper-1`.

Leave the backend unset to retain legacy HTTP defaults and credential lookup.
The historical standalone Node Telegram ingress unit used
`https://whisper.bezrabotnyi.com/v1/audio/transcriptions`; it has been
removed from source and this is not a universal default. Configure the
active worker explicitly rather than relying on a retired unit. Without an explicit backend or voice URL, recordings
using `whisper-1` may first use `USERIO_MESH_CORE_SOCKET` (`stt:whisper-1`).
Select `http` explicitly to bypass that socket even when OCR uses it.

For live and recorded calls, `AGENTCALL_STT_URL` selects a separate HTTP
provider with its own `AGENTCALL_STT_API_KEY` and `AGENTCALL_STT_MODEL`
(default `whisper-1`). The shared key, model and streaming flag are not
inherited by that URL. Without a URL override, voice key/model overrides
still take precedence. Telegram's explicit request endpoint and model options
take precedence over environment settings.

## Batch versus streaming

Telegram and MAX attachments use batch JSON. MAX diarization requests verbose
JSON and requires segments. Recorded calls upload WAV chunks with verbose JSON
for timing. Live voice normally uploads one completed turn as WAV and reads
JSON. Set `USERIO_STT_STREAM=1` only for a provider supporting transcript SSE:
the voice client sends `stream=true`, delivers `transcript.text.delta` events
to the optional callback and requires `transcript.text.done` for final text.
An incomplete stream fails; there is no automatic second submission. This is
streaming **output**, not continuous microphone upload. Other clients stay batch.

## OCR and dispatch outcomes

Image attachment extraction tries the configured or discovered mesh-core Unix
socket (`ocr:image`, raw image bytes in standard base64, UTF-8 result and
`served_by`). If the socket cannot connect, it can use `USERIO_OCR_URL`
(raw bytes, image MIME type, plain UTF-8 response), then the local
`USERIO_OCR_BINARY` with `USERIO_OCR_MODELS`. To isolate standalone OCR on a
machine with an existing mesh socket, point `USERIO_MESH_CORE_SOCKET` at a
nonexistent private path. PDF document extraction is separate.

After possible mesh submission, a lost response, timeout or malformed reply
does not authorize resubmission. OCR returns `mesh_outcome_unknown` with
`mesh_task_id`. The legacy `/v1/task/run` route has no durable lookup; retain
the ID for investigation. This guarantee concerns the mesh dispatch boundary.

## Isolated acceptance

- [MCP OCR checks](../../tests/test_mcp_local_ocr.py): synthetic PNG through
  HTTP/MCP to an independent Tesseract-backed HTTP provider; dropped mesh reply
  with zero HTTP fallback calls; separate real mesh worker returned text and
  its identity. The optional worker check requires `USERIO_QA_MESH_SOCKET`.
- [STT checks](https://github.com/megamen32/universal-userio/blob/566a404108f693d3829b4ebe2f5ffee9e0cd9f0f/tests/test_stt_provider_compatibility.py): all four clients
  exercised each selection with an isolated HTTP harness. Real two-node GigaAM
  recognized the synthetic full clip through MAX, Telegram and recordings.
  Voice batch and SSE recognized the second turn and SSE deltas matched final
  text. The full 8 kHz clip lost its first sentence; full-clip recognition is
  not established by the single-turn test. Real checks require an authorized
  `USERIO_QA_GIGAAM_URL` and `USERIO_QA_GIGAAM_WAV` synthetic fixture.
