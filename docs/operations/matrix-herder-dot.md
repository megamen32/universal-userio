# Inbound Matrix contact for a Herder Dot

See [communications ownership](../COMMUNICATIONS-ARCHITECTURE.md#separate-channel-capabilities)
and the [UserIO rollout and rollback procedure](../container-deployment.md).
This route is for one dedicated contact (Gosha), not the general Secretary
account or an outbound call route. Do not copy production identities into this
repository.

## Configure the existing UserIO runtime

1. Bind a managed Matrix callee and its exact allowed caller on both the backend
   Matrix intake and the existing voice host. Configure
   \`USERIO_MATRIX_DOT_ACCOUNT_REF\`, \`USERIO_MATRIX_DOT_CALLEE\`, and
   \`USERIO_MATRIX_DOT_CALLER\` in the protected environments of those processes.
   The first is the managed UserIO account reference; the others are full
   Matrix IDs. The callee must also be in \`USERIO_MATRIX_INBOUND_ACCOUNTS\`, and
   the caller must be in the voice host's verified Matrix identity registry.
   Require a room with just that pair, existing MatrixRTC readiness, and no
   phone fallback. Do not configure this dedicated contact on an old image.
2. On the voice host, specify the Herder endpoint with
   \`AGENTCALL_MATRIX_DOT_MCP_URL\` (HTTPS), and mount the service-owned mode-0600
   credential file at the protected path in \`AGENTCALL_MATRIX_DOT_TOKEN_FILE\`.
   Confirm this credential may create a child of the exact Dot and deliver,
   read, and stop only the intended call chains. Do not substitute a general
   owner credential for a missing service grant. Discover the installed
   \`session_create\`, \`deliver_message\`, \`deliver_receipt\`, \`session_messages\`,
   \`session_status\`, and \`session_stop\` via MCP \`tools/list\`. Separately verify
   the instance and its ability to create inside the selected ChatGPT session.
3. Choose the Dot on one line in the voice host environment, for example
   \`AGENTCALL_MATRIX_DOT_TARGET=instance-example/session:example\`. Herder creates
   a child with the first question and sends later questions only to that
   child. No completion notification goes to the parent. UserIO does not replay
   the caller's question on a lost response. The chain keeps the full text;
   the RTC call speaks only the short answer. There is no separate audio
   recording or transcription job for this contact.
4. Use the existing rollout's active-call and receipt gates. Stage the voice
   host before allowing this callee into inbound intake. Roll back by closing
   admission for this contact, reading existing receipts and draining the call
   and its chain, then restoring the previously verified image/config under
   the rollout procedure. Keep the chain and the existing call-store ledger.
   Never fall through to the Secretary, a legacy Dot bridge, or a phone.

## Acceptance and timing

Use only isolated, dedicated Matrix test bots and a private room; verify the
actual test account references, room, participant readback and absent phone
route before attempting the call. The hosted [isolated Matrix media fixture](../../tests/manual/isolated_matrix_media/README.md)
has no route to real Herder; do not loosen that fixture's isolation. Use a
separately approved test route with a narrowly scoped Herder grant for the
real-Dot acceptance. Do not call or notify the owner.

- From the allowed test bot, call the contact and ask two voice questions, the
  second dependent on the first answer. Hear a short holding word and both
  answers. Interrupt one spoken answer; the remaining audio should stop.
- Record end-of-utterance to holding word and end-of-utterance to first answer
  word for both turns. For local comparison the shared engine logs
  \`utterance_end_to_progress_pcm_ms\` and \`utterance_end_to_pcm_ms\`. These measure
  first PCM handed to the writer, not sound heard by the Matrix client.
- Hang up; verify recipient and callee leave MatrixRTC, call work has stopped,
  and both turns remain in the same Herder child. From an unallowed test
  caller, verify there is no answer and no new chain.
- Retain the timing and sanitized receipt privately, without chat excerpts or
  credentials. Only after verified acceptance, share the live Matrix contact
  privately: «Откройте контакт „Гоша“ в Matrix и нажмите голосовой вызов».
