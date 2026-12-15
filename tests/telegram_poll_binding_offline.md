# Telegram poll binding: offline experiment

Run `node --test tests/telegram_poll_binding_offline.test.cjs`. Requires installed GramJS 2.26.22 at `/opt/userio-telegram-qr/node_modules/telegram`; override with `GRAMJS_ROOT`. No network, session, authentication, user data or Telegram client is used. Uses actual GramJS TL serialization, deserialization, and a synthetic invoke stub.

Pinned layer 198's `messages.getPollResults#73bb643b` takes peer and message id, but its `updateMessagePoll#aca1657b` contains poll ID, optional poll and results, not peer or message ID. `MessageMediaUnsupported#9f84f49e` contains no poll ID. Therefore for an unsupported fresh source there is no independent source-to-poll binding in these constructors. A poll update with a matching nested definition is not independent proof. The fixture returns capability evidence only, never text, totals or voter IDs. An independently supplied fresh source poll ID supports matching in the fixture; mismatches, missing definitions, multiple updates and invalid scopes fail closed.

These are synthetic observations, not proof of the live RPC response or that the unavailable message is a poll. No public API or runtime extension is added. A newer layer or another authorized client may expose a source-bound poll, but requires a separate protocol and safety assessment.
