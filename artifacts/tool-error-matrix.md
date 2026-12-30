# UserIO tool-error matrix

Cases: 375 rows across 95 tools.

## Before/after summary

The same 375-case matrix was run on the parent commit and this commit.

| Case | Before actionable | After actionable | After warning/accepted | Before opaque/internal | After opaque/internal |
|---|---:|---:|---:|---:|---:|
| missing | 8 | 81 | 4 | 14 | 0 |
| wrong_type | 9 | 90 | 5 | 18 | 0 |
| unknown_extra | 1 | 68 | 27 | 24 | 0 |
| nonexistent_id | 1 | 17 | 10 | 22 | 12 |
| person_channel | 0 | 0 | 2 | 4 | 2 |

## Classification counts

| Case | Classification | Count |
|---|---|---:|
| missing | accepted | 4 |
| missing | actionable_validation | 81 |
| missing | scope_refusal | 1 |
| nonexistent_id | accepted | 10 |
| nonexistent_id | actionable_validation | 17 |
| nonexistent_id | empty_or_not_found | 5 |
| nonexistent_id | opaque_or_provider | 12 |
| nonexistent_id | scope_refusal | 51 |
| person_channel | accepted | 2 |
| person_channel | opaque_or_provider | 2 |
| unknown_extra | actionable_validation | 68 |
| unknown_extra | warning_ignored | 27 |
| wrong_type | actionable_validation | 90 |
| wrong_type | warning_ignored | 5 |

## Answers

| Tool | Case | Classification | Answer |
|---|---|---|---|
| `search` | missing | actionable_validation | `{"ok":false,"error":"field query: expected a required string"}` |
| `search` | wrong_type | actionable_validation | `{"ok":false,"error":"field query: expected string, got integer"}` |
| `search` | unknown_extra | warning_ignored | `{"results":[],"warnings":["field unknown_field is unknown and was ignored; known: query"]}` |
| `search` | nonexistent_id | empty_or_not_found | `{"results":[]}` |
| `fetch` | missing | actionable_validation | `{"ok":false,"error":"field id: expected a required string"}` |
| `fetch` | wrong_type | actionable_validation | `{"ok":false,"error":"field id: expected string, got integer"}` |
| `fetch` | unknown_extra | warning_ignored | `{"ok":false,"error":"not found","warnings":["field unknown_field is unknown and was ignored; known: id"]}` |
| `fetch` | nonexistent_id | empty_or_not_found | `{"ok":false,"error":"not found"}` |
| `userio.channels.list` | wrong_type | actionable_validation | `{"ok":false,"error":"field channel: expected string, got integer"}` |
| `userio.channels.list` | unknown_extra | warning_ignored | `{"ok":true,"chats":[],"warnings":["field unknown_field is unknown and was ignored; known: channel, limit, ignored_chats, search, scope, mode, match_type, offset, conversation_ids, account_ref"]}` |
| `userio.channels.list` | nonexistent_id | accepted | `{"ok":true,"chats":[]}` |
| `userio.channels.list` | person_channel | accepted | `{"ok":true,"chats":[]}` |
| `userio.channels.search` | wrong_type | actionable_validation | `{"ok":false,"error":"field query: expected string, got integer"}` |
| `userio.channels.search` | unknown_extra | warning_ignored | `{"ok":false,"error":"search requires query, conversation_id or message_id","warnings":["field unknown_field is unknown and was ignored; known: query, conversation_id, message_id, channel, scope, mode, match_type, account_ref, conversation_ids, limit, offset, ignored_chats"]}` |
| `userio.channels.search` | nonexistent_id | accepted | `{"ok":true,"scope":"conversation","results":[],"coverage":{"text":{"messages":0,"conversations":0,"exact":true,"age_seconds":0}},"semantic":{"available":false,"enabled":false,"model":"","collection":"","dimensions":0},"mode_used":"exact_id","offset":0,"limit":100,"next_offset":0}` |
| `userio.channels.search` | person_channel | opaque_or_provider | `{"ok":false,"error":"search requires query, conversation_id or message_id"}` |
| `userio.channels.export` | wrong_type | actionable_validation | `{"ok":false,"error":"field conversation_id: expected string, got integer"}` |
| `userio.channels.export` | unknown_extra | actionable_validation | `{"ok":false,"error":"field unknown_field: expected no additional fields; allowed: conversation_id, include_images, since, until, max_messages"}` |
| `userio.channels.export` | nonexistent_id | empty_or_not_found | `{"ok":false,"error":"conversation not found"}` |
| `userio.contacts.resolve` | missing | actionable_validation | `{"ok":false,"error":"field account_ref: expected a required string"}` |
| `userio.contacts.resolve` | wrong_type | actionable_validation | `{"ok":false,"error":"field account_ref: expected string, got integer"}` |
| `userio.contacts.resolve` | unknown_extra | actionable_validation | `{"ok":false,"error":"field unknown_field: expected no additional fields; allowed: account_ref, identifier"}` |
| `userio.contacts.resolve` | nonexistent_id | scope_refusal | `{"ok":false,"error":"read_only_token"}` |
| `userio.channels.read` | wrong_type | actionable_validation | `{"ok":false,"error":"field channel: expected string, got integer"}` |
| `userio.channels.read` | unknown_extra | warning_ignored | `{"ok":false,"error":"provide exactly one of chat_id or message_id","warnings":["field unknown_field is unknown and was ignored; known: channel, chat_id, message_id, before_id, history_limit, ignored_chats, include_images"]}` |
| `userio.channels.read` | nonexistent_id | actionable_validation | `{"ok":false,"error":"field before_id: expected integer, got missing-id"}` |
| `userio.channels.read` | person_channel | opaque_or_provider | `{"ok":false,"error":"provide exactly one of chat_id or message_id"}` |
| `userio.channels.download` | missing | actionable_validation | `{"ok":false,"error":"field file_ref: expected a required string"}` |
| `userio.channels.download` | wrong_type | actionable_validation | `{"ok":false,"error":"field file_ref: expected string, got integer"}` |
| `userio.channels.download` | unknown_extra | actionable_validation | `{"ok":false,"error":"field unknown_field: expected no additional fields; allowed: file_ref, mode, attachment_index, include_images"}` |
| `userio.channels.download` | nonexistent_id | opaque_or_provider | `{"ok":false,"error":"not supported by adapter"}` |
| `userio.workspace.poll` | wrong_type | actionable_validation | `{"ok":false,"error":"field after: expected integer, got wrong"}` |
| `userio.workspace.poll` | unknown_extra | warning_ignored | `{"ok":true,"schema":"universal.workspace-events.v1","events":[],"cursor":0,"head":0,"warnings":["field unknown_field is unknown and was ignored; known: after, limit"]}` |
| `userio.workspace.poll` | nonexistent_id | accepted | `{"ok":true,"schema":"universal.workspace-events.v1","events":[],"cursor":0,"head":0}` |
| `userio.workspace.claim` | missing | actionable_validation | `{"ok":false,"error":"field worker_id: expected a required string"}` |
| `userio.workspace.claim` | wrong_type | actionable_validation | `{"ok":false,"error":"field worker_id: expected string, got integer"}` |
| `userio.workspace.claim` | unknown_extra | actionable_validation | `{"ok":false,"error":"field unknown_field: expected no additional fields; allowed: worker_id, lease_seconds, after, telegram_direct_only"}` |
| `userio.workspace.claim` | nonexistent_id | scope_refusal | `{"ok":false,"error":"read_only_token"}` |
| `userio.workspace.renew` | missing | actionable_validation | `{"ok":false,"error":"field event_seq: expected a required integer"}` |
| `userio.workspace.renew` | wrong_type | actionable_validation | `{"ok":false,"error":"field event_seq: expected integer, got wrong"}` |
| `userio.workspace.renew` | unknown_extra | actionable_validation | `{"ok":false,"error":"field unknown_field: expected no additional fields; allowed: event_seq, worker_id, lease_token, lease_seconds"}` |
| `userio.workspace.renew` | nonexistent_id | scope_refusal | `{"ok":false,"error":"read_only_token"}` |
| `userio.workspace.complete` | missing | actionable_validation | `{"ok":false,"error":"field event_seq: expected a required integer"}` |
| `userio.workspace.complete` | wrong_type | actionable_validation | `{"ok":false,"error":"field event_seq: expected integer, got wrong"}` |
| `userio.workspace.complete` | unknown_extra | actionable_validation | `{"ok":false,"error":"field unknown_field: expected no additional fields; allowed: event_seq, worker_id, lease_token, detail"}` |
| `userio.workspace.complete` | nonexistent_id | scope_refusal | `{"ok":false,"error":"read_only_token"}` |
| `userio.workspace.fail` | missing | actionable_validation | `{"ok":false,"error":"field event_seq: expected a required integer"}` |
| `userio.workspace.fail` | wrong_type | actionable_validation | `{"ok":false,"error":"field event_seq: expected integer, got wrong"}` |
| `userio.workspace.fail` | unknown_extra | actionable_validation | `{"ok":false,"error":"field unknown_field: expected no additional fields; allowed: event_seq, worker_id, lease_token, detail"}` |
| `userio.workspace.fail` | nonexistent_id | scope_refusal | `{"ok":false,"error":"read_only_token"}` |
| `userio.workspace.claim_log` | missing | actionable_validation | `{"ok":false,"error":"field event_seq: expected a required integer"}` |
| `userio.workspace.claim_log` | wrong_type | actionable_validation | `{"ok":false,"error":"field event_seq: expected integer, got wrong"}` |
| `userio.workspace.claim_log` | unknown_extra | warning_ignored | `{"ok":false,"error":"workspace claim not found","warnings":["field unknown_field is unknown and was ignored; known: event_seq"]}` |
| `userio.workspace.claim_log` | nonexistent_id | empty_or_not_found | `{"ok":false,"error":"workspace claim not found"}` |
| `userio.workspace.exclusions.list` | missing | accepted | `{"ok":true,"exclusions":[]}` |
| `userio.workspace.exclusions.list` | wrong_type | warning_ignored | `{"ok":true,"exclusions":[],"warnings":["field wrong is unknown and was ignored; known: "]}` |
| `userio.workspace.exclusions.list` | unknown_extra | warning_ignored | `{"ok":true,"exclusions":[],"warnings":["field unknown_field is unknown and was ignored; known: "]}` |
| `userio.workspace.exclusions.list` | nonexistent_id | accepted | `{"ok":true,"exclusions":[]}` |
| `userio.workspace.exclusions.add` | missing | actionable_validation | `{"ok":false,"error":"field conversation_id: expected a required string"}` |
| `userio.workspace.exclusions.add` | wrong_type | actionable_validation | `{"ok":false,"error":"field conversation_id: expected string, got integer"}` |
| `userio.workspace.exclusions.add` | unknown_extra | actionable_validation | `{"ok":false,"error":"field unknown_field: expected no additional fields; allowed: conversation_id, reason"}` |
| `userio.workspace.exclusions.add` | nonexistent_id | scope_refusal | `{"ok":false,"error":"read_only_token"}` |
| `userio.workspace.exclusions.remove` | missing | actionable_validation | `{"ok":false,"error":"field conversation_id: expected a required string"}` |
| `userio.workspace.exclusions.remove` | wrong_type | actionable_validation | `{"ok":false,"error":"field conversation_id: expected string, got integer"}` |
| `userio.workspace.exclusions.remove` | unknown_extra | actionable_validation | `{"ok":false,"error":"field unknown_field: expected no additional fields; allowed: conversation_id"}` |
| `userio.workspace.exclusions.remove` | nonexistent_id | scope_refusal | `{"ok":false,"error":"read_only_token"}` |
| `userio.workspace.policy.get` | missing | accepted | `{"ok":true,"defaults":{"direct":true,"group":false,"channel":false,"unknown":false,"telegram_bot":false},"revision":0}` |
| `userio.workspace.policy.get` | wrong_type | warning_ignored | `{"ok":true,"defaults":{"direct":true,"group":false,"channel":false,"unknown":false,"telegram_bot":false},"revision":0,"warnings":["field wrong is unknown and was ignored; known: "]}` |
| `userio.workspace.policy.get` | unknown_extra | warning_ignored | `{"ok":true,"defaults":{"direct":true,"group":false,"channel":false,"unknown":false,"telegram_bot":false},"revision":0,"warnings":["field unknown_field is unknown and was ignored; known: "]}` |
| `userio.workspace.policy.get` | nonexistent_id | accepted | `{"ok":true,"defaults":{"direct":true,"group":false,"channel":false,"unknown":false,"telegram_bot":false},"revision":0}` |
| `userio.workspace.policy.set_default` | missing | actionable_validation | `{"ok":false,"error":"field conversation_kind: expected a required string"}` |
| `userio.workspace.policy.set_default` | wrong_type | actionable_validation | `{"ok":false,"error":"field conversation_kind: expected string, got integer"}` |
| `userio.workspace.policy.set_default` | unknown_extra | actionable_validation | `{"ok":false,"error":"field unknown_field: expected no additional fields; allowed: conversation_kind, enabled"}` |
| `userio.workspace.policy.set_default` | nonexistent_id | actionable_validation | `{"ok":false,"error":"field conversation_kind: expected a known value, got missing-id; allowed: direct, group, channel, unknown, telegram_bot"}` |
| `userio.workspace.policy.telegram_bots.set` | missing | actionable_validation | `{"ok":false,"error":"field enabled: expected a required boolean"}` |
| `userio.workspace.policy.telegram_bots.set` | wrong_type | actionable_validation | `{"ok":false,"error":"field enabled: expected boolean, got wrong"}` |
| `userio.workspace.policy.telegram_bots.set` | unknown_extra | actionable_validation | `{"ok":false,"error":"field unknown_field: expected no additional fields; allowed: enabled"}` |
| `userio.workspace.policy.telegram_bots.set` | nonexistent_id | scope_refusal | `{"ok":false,"error":"read_only_token"}` |
| `userio.workspace.policy.chats.list` | wrong_type | actionable_validation | `{"ok":false,"error":"field source: expected string, got integer"}` |
| `userio.workspace.policy.chats.list` | unknown_extra | warning_ignored | `{"ok":true,"chats":[],"revision":0,"warnings":["field unknown_field is unknown and was ignored; known: source, account_ref, peer_id, conversation_kind, action, query, limit, offset"]}` |
| `userio.workspace.policy.chats.list` | nonexistent_id | accepted | `{"ok":true,"chats":[],"revision":0}` |
| `userio.workspace.policy.chats.set` | missing | actionable_validation | `{"ok":false,"error":"field conversation_id: expected a required string"}` |
| `userio.workspace.policy.chats.set` | wrong_type | actionable_validation | `{"ok":false,"error":"field conversation_id: expected string, got integer"}` |
| `userio.workspace.policy.chats.set` | unknown_extra | actionable_validation | `{"ok":false,"error":"field unknown_field: expected no additional fields; allowed: conversation_id, action, reason"}` |
| `userio.workspace.policy.chats.set` | nonexistent_id | actionable_validation | `{"ok":false,"error":"field action: expected a known value, got missing-id; allowed: allow, ignore, inherit"}` |
| `userio.workspace.policy.evaluate` | missing | actionable_validation | `{"ok":false,"error":"field conversation_id: expected a required string"}` |
| `userio.workspace.policy.evaluate` | wrong_type | actionable_validation | `{"ok":false,"error":"field conversation_id: expected string, got integer"}` |
| `userio.workspace.policy.evaluate` | unknown_extra | warning_ignored | `{"ok":false,"error":"conversation not found","warnings":["field unknown_field is unknown and was ignored; known: conversation_id"]}` |
| `userio.workspace.policy.evaluate` | nonexistent_id | empty_or_not_found | `{"ok":false,"error":"conversation not found"}` |
| `userio.workspace.triage.get` | missing | accepted | `{"ok":true,"settings":{"enabled":true,"threshold":0.75,"min_confidence":0.65,"revision":1,"policy_version":"workspace-triage-v1:r1"}}` |
| `userio.workspace.triage.get` | wrong_type | warning_ignored | `{"ok":true,"settings":{"enabled":true,"threshold":0.75,"min_confidence":0.65,"revision":1,"policy_version":"workspace-triage-v1:r1"},"warnings":["field wrong is unknown and was ignored; known: "]}` |
| `userio.workspace.triage.get` | unknown_extra | warning_ignored | `{"ok":true,"settings":{"enabled":true,"threshold":0.75,"min_confidence":0.65,"revision":1,"policy_version":"workspace-triage-v1:r1"},"warnings":["field unknown_field is unknown and was ignored; known: "]}` |
| `userio.workspace.triage.get` | nonexistent_id | accepted | `{"ok":true,"settings":{"enabled":true,"threshold":0.75,"min_confidence":0.65,"revision":1,"policy_version":"workspace-triage-v1:r1"}}` |
| `userio.workspace.triage.set` | wrong_type | actionable_validation | `{"ok":false,"error":"field enabled: expected boolean, got wrong"}` |
| `userio.workspace.triage.set` | unknown_extra | actionable_validation | `{"ok":false,"error":"field unknown_field: expected no additional fields; allowed: enabled, threshold, min_confidence"}` |
| `userio.workspace.triage.set` | nonexistent_id | scope_refusal | `{"ok":false,"error":"read_only_token"}` |
| `userio.workspace.triage.feedback` | missing | actionable_validation | `{"ok":false,"error":"field event_seq: expected a required integer"}` |
| `userio.workspace.triage.feedback` | wrong_type | actionable_validation | `{"ok":false,"error":"field event_seq: expected integer, got wrong"}` |
| `userio.workspace.triage.feedback` | unknown_extra | actionable_validation | `{"ok":false,"error":"field unknown_field: expected no additional fields; allowed: event_seq, request_id, label"}` |
| `userio.workspace.triage.feedback` | nonexistent_id | actionable_validation | `{"ok":false,"error":"field label: expected a known value, got missing-id; allowed: important, not_important, ignore_chat"}` |
| `userio.users.create` | missing | actionable_validation | `{"ok":false,"error":"field username: expected a required string"}` |
| `userio.users.create` | wrong_type | actionable_validation | `{"ok":false,"error":"field username: expected string, got integer"}` |
| `userio.users.create` | unknown_extra | actionable_validation | `{"ok":false,"error":"field unknown_field: expected no additional fields; allowed: username, password"}` |
| `userio.users.create` | nonexistent_id | scope_refusal | `{"ok":false,"error":"read_only_token"}` |
| `userio.inbox.list_new` | wrong_type | actionable_validation | `{"ok":false,"error":"field limit: expected integer, got wrong"}` |
| `userio.inbox.list_new` | unknown_extra | warning_ignored | `{"ok":true,"messages":[],"warnings":["field unknown_field is unknown and was ignored; known: limit, channel, ignored_chats"]}` |
| `userio.inbox.list_new` | nonexistent_id | accepted | `{"ok":true,"messages":[]}` |
| `userio.inbox.list_new` | person_channel | accepted | `{"ok":true,"messages":[]}` |
| `userio.conversation.get` | missing | actionable_validation | `{"ok":false,"error":"field conversation_id: expected a required string"}` |
| `userio.conversation.get` | wrong_type | actionable_validation | `{"ok":false,"error":"field conversation_id: expected string, got integer"}` |
| `userio.conversation.get` | unknown_extra | warning_ignored | `{"ok":true,"conversation":null,"warnings":["field unknown_field is unknown and was ignored; known: conversation_id, ignored_chats"]}` |
| `userio.conversation.get` | nonexistent_id | accepted | `{"ok":true,"conversation":null}` |
| `userio.message.mark_seen` | missing | actionable_validation | `{"ok":false,"error":"field source: expected a required string"}` |
| `userio.message.mark_seen` | wrong_type | actionable_validation | `{"ok":false,"error":"field source: expected string, got integer"}` |
| `userio.message.mark_seen` | unknown_extra | actionable_validation | `{"ok":false,"error":"field unknown_field: expected no additional fields; allowed: source, message_id"}` |
| `userio.message.mark_seen` | nonexistent_id | scope_refusal | `{"ok":false,"error":"read_only_token"}` |
| `userio.messages.react` | missing | actionable_validation | `{"ok":false,"error":"field conversation_id: expected a required string"}` |
| `userio.messages.react` | wrong_type | actionable_validation | `{"ok":false,"error":"field conversation_id: expected string, got integer"}` |
| `userio.messages.react` | unknown_extra | actionable_validation | `{"ok":false,"error":"field unknown_field: expected no additional fields; allowed: conversation_id, message_id, emoji, confirm, request_id"}` |
| `userio.messages.react` | nonexistent_id | scope_refusal | `{"ok":false,"error":"read_only_token"}` |
| `userio.draft.status` | missing | actionable_validation | `{"ok":false,"error":"field conversation_id: expected a required string"}` |
| `userio.draft.status` | wrong_type | actionable_validation | `{"ok":false,"error":"field conversation_id: expected string, got integer"}` |
| `userio.draft.status` | unknown_extra | actionable_validation | `{"ok":false,"error":"field unknown_field: expected no additional fields; allowed: conversation_id, draft_id, request_id"}` |
| `userio.draft.status` | nonexistent_id | scope_refusal | `{"ok":false,"error":"read_only_token"}` |
| `userio.draft.update` | missing | actionable_validation | `{"ok":false,"error":"field draft_id: expected a required string"}` |
| `userio.draft.update` | wrong_type | actionable_validation | `{"ok":false,"error":"field draft_id: expected string, got integer"}` |
| `userio.draft.update` | unknown_extra | actionable_validation | `{"ok":false,"error":"field unknown_field: expected no additional fields; allowed: draft_id, body"}` |
| `userio.draft.update` | nonexistent_id | scope_refusal | `{"ok":false,"error":"read_only_token"}` |
| `userio.draft.delete` | missing | actionable_validation | `{"ok":false,"error":"field draft_id: expected a required string"}` |
| `userio.draft.delete` | wrong_type | actionable_validation | `{"ok":false,"error":"field draft_id: expected string, got integer"}` |
| `userio.draft.delete` | unknown_extra | actionable_validation | `{"ok":false,"error":"field unknown_field: expected no additional fields; allowed: draft_id"}` |
| `userio.draft.delete` | nonexistent_id | scope_refusal | `{"ok":false,"error":"read_only_token"}` |
| `userio.draft.reconcile_delivery` | missing | actionable_validation | `{"ok":false,"error":"field draft_id: expected a required string"}` |
| `userio.draft.reconcile_delivery` | wrong_type | actionable_validation | `{"ok":false,"error":"field draft_id: expected string, got integer"}` |
| `userio.draft.reconcile_delivery` | unknown_extra | actionable_validation | `{"ok":false,"error":"field unknown_field: expected no additional fields; allowed: draft_id, confirm, expected_text, expected_chat_id, expected_attachments, provider_history, connector_available_since"}` |
| `userio.draft.reconcile_delivery` | nonexistent_id | scope_refusal | `{"ok":false,"error":"read_only_token"}` |
| `userio.conversation.delete_local` | missing | actionable_validation | `{"ok":false,"error":"field conversation_id: expected a required string"}` |
| `userio.conversation.delete_local` | wrong_type | actionable_validation | `{"ok":false,"error":"field conversation_id: expected string, got integer"}` |
| `userio.conversation.delete_local` | unknown_extra | actionable_validation | `{"ok":false,"error":"field unknown_field: expected no additional fields; allowed: conversation_id, confirm"}` |
| `userio.conversation.delete_local` | nonexistent_id | scope_refusal | `{"ok":false,"error":"read_only_token"}` |
| `userio.web_session.issue` | missing | actionable_validation | `{"ok":false,"error":"field audience: expected a required string"}` |
| `userio.web_session.issue` | wrong_type | actionable_validation | `{"ok":false,"error":"field audience: expected string, got integer"}` |
| `userio.web_session.issue` | unknown_extra | actionable_validation | `{"ok":false,"error":"field unknown_field: expected no additional fields; allowed: audience, code_challenge"}` |
| `userio.web_session.issue` | nonexistent_id | actionable_validation | `{"ok":false,"error":"field audience: expected a known value, got missing-id; allowed: https://userio.dmo.airlockrun.ru"}` |
| `userio.accounts.list` | missing | accepted | `{"ok":true,"accounts":[]}` |
| `userio.accounts.list` | wrong_type | warning_ignored | `{"ok":true,"accounts":[],"warnings":["field wrong is unknown and was ignored; known: "]}` |
| `userio.accounts.list` | unknown_extra | warning_ignored | `{"ok":true,"accounts":[],"warnings":["field unknown_field is unknown and was ignored; known: "]}` |
| `userio.accounts.list` | nonexistent_id | accepted | `{"ok":true,"accounts":[]}` |
| `userio.ai.propose` | missing | actionable_validation | `{"ok":false,"error":"field conversation_id: expected a required string"}` |
| `userio.ai.propose` | wrong_type | actionable_validation | `{"ok":false,"error":"field conversation_id: expected string, got integer"}` |
| `userio.ai.propose` | unknown_extra | actionable_validation | `{"ok":false,"error":"field unknown_field: expected no additional fields; allowed: conversation_id, source, message_id, sender, body, limit"}` |
| `userio.ai.propose` | nonexistent_id | scope_refusal | `{"ok":false,"error":"read_only_token"}` |
| `userio.accounts.add` | wrong_type | actionable_validation | `{"ok":false,"error":"field provider: expected string, got integer"}` |
| `userio.accounts.add` | unknown_extra | warning_ignored | `{"ok":false,"error":"read_only_token","warnings":["field unknown_field is unknown and was ignored; known: provider"]}` |
| `userio.accounts.add` | nonexistent_id | scope_refusal | `{"ok":false,"error":"read_only_token"}` |
| `userio.messenger.account_read` | missing | actionable_validation | `{"ok":false,"error":"field account_ref: expected a required string"}` |
| `userio.messenger.account_read` | wrong_type | actionable_validation | `{"ok":false,"error":"field account_ref: expected string, got integer"}` |
| `userio.messenger.account_read` | unknown_extra | actionable_validation | `{"ok":false,"error":"field unknown_field: expected no additional fields; allowed: account_ref, peer_ref, conversation_id, request_id, query, limit, operation, identifier, after, cursor"}` |
| `userio.messenger.account_read` | nonexistent_id | actionable_validation | `{"ok":false,"error":"field operation: expected a known value, got missing-id; allowed: flags, account_events, reconcile, history_page, search_groups, profile, conversation, own_profile"}` |
| `userio.messenger.account_write` | missing | actionable_validation | `{"ok":false,"error":"field account_ref: expected a required string"}` |
| `userio.messenger.account_write` | wrong_type | actionable_validation | `{"ok":false,"error":"field account_ref: expected string, got integer"}` |
| `userio.messenger.account_write` | unknown_extra | actionable_validation | `{"ok":false,"error":"field unknown_field: expected no additional fields; allowed: account_ref, peer_ref, conversation_id, request_id, query, limit, operation, message_ref, confirm, text, entities, display_name, about, remove_photo_ref, photo, original"}` |
| `userio.messenger.account_write` | nonexistent_id | actionable_validation | `{"ok":false,"error":"field operation: expected a known value, got missing-id; allowed: join_group, delete_own, forward, set_profile"}` |
| `userio.messenger.has_contacted` | missing | actionable_validation | `{"ok":false,"error":"field account_ref: expected a required string"}` |
| `userio.messenger.has_contacted` | wrong_type | actionable_validation | `{"ok":false,"error":"field account_ref: expected string, got integer"}` |
| `userio.messenger.has_contacted` | unknown_extra | actionable_validation | `{"ok":false,"error":"field unknown_field: expected no additional fields; allowed: account_ref, conversation_id, telegram_username, limit, max_pages, refresh"}` |
| `userio.messenger.has_contacted` | nonexistent_id | opaque_or_provider | `{"ok":false,"error":"account_not_found"}` |
| `userio.messenger.upload` | missing | actionable_validation | `{"ok":false,"error":"field account_ref: expected a required string"}` |
| `userio.messenger.upload` | wrong_type | actionable_validation | `{"ok":false,"error":"field account_ref: expected string, got integer"}` |
| `userio.messenger.upload` | unknown_extra | actionable_validation | `{"ok":false,"error":"field unknown_field: expected no additional fields; allowed: account_ref, conversation_id, source_message_id, filename, mime_type, data_base64, sha256, request_id"}` |
| `userio.messenger.upload` | nonexistent_id | scope_refusal | `{"ok":false,"error":"read_only_token"}` |
| `userio.messenger.upload_status` | missing | actionable_validation | `{"ok":false,"error":"field account_ref: expected a required string"}` |
| `userio.messenger.upload_status` | wrong_type | actionable_validation | `{"ok":false,"error":"field account_ref: expected string, got integer"}` |
| `userio.messenger.upload_status` | unknown_extra | actionable_validation | `{"ok":false,"error":"field unknown_field: expected no additional fields; allowed: account_ref, conversation_id, source_message_id, request_id"}` |
| `userio.messenger.upload_status` | nonexistent_id | scope_refusal | `{"ok":false,"error":"read_only_token"}` |
| `userio.messenger.events` | missing | actionable_validation | `{"ok":false,"error":"field account_ref: expected a required string"}` |
| `userio.messenger.events` | wrong_type | actionable_validation | `{"ok":false,"error":"field account_ref: expected string, got integer"}` |
| `userio.messenger.events` | unknown_extra | warning_ignored | `{"ok":false,"error":"account_not_found","warnings":["field unknown_field is unknown and was ignored; known: account_ref, after, limit"]}` |
| `userio.messenger.events` | nonexistent_id | opaque_or_provider | `{"ok":false,"error":"account_not_found"}` |
| `userio.messenger.media` | missing | actionable_validation | `{"ok":false,"error":"field account_ref: expected a required string"}` |
| `userio.messenger.media` | wrong_type | actionable_validation | `{"ok":false,"error":"field account_ref: expected string, got integer"}` |
| `userio.messenger.media` | unknown_extra | actionable_validation | `{"ok":false,"error":"field unknown_field: expected no additional fields; allowed: account_ref, conversation_id, message_id, attachment_index"}` |
| `userio.messenger.media` | nonexistent_id | opaque_or_provider | `{"ok":false,"error":"account_not_found"}` |
| `userio.messenger.resolve` | missing | actionable_validation | `{"ok":false,"error":"field account_ref: expected a required string"}` |
| `userio.messenger.resolve` | wrong_type | actionable_validation | `{"ok":false,"error":"field account_ref: expected string, got integer"}` |
| `userio.messenger.resolve` | unknown_extra | actionable_validation | `{"ok":false,"error":"field unknown_field: expected no additional fields; allowed: account_ref, peer_id, provider_message_id"}` |
| `userio.messenger.resolve` | nonexistent_id | opaque_or_provider | `{"ok":false,"error":"account_not_found"}` |
| `userio.messenger.capabilities` | missing | actionable_validation | `{"ok":false,"error":"field account_ref: expected a required string"}` |
| `userio.messenger.capabilities` | wrong_type | actionable_validation | `{"ok":false,"error":"field account_ref: expected string, got integer"}` |
| `userio.messenger.capabilities` | unknown_extra | warning_ignored | `{"ok":false,"error":"account_not_found","warnings":["field unknown_field is unknown and was ignored; known: account_ref"]}` |
| `userio.messenger.capabilities` | nonexistent_id | opaque_or_provider | `{"ok":false,"error":"account_not_found"}` |
| `userio.messenger.history` | missing | actionable_validation | `{"ok":false,"error":"field account_ref: expected a required string"}` |
| `userio.messenger.history` | wrong_type | actionable_validation | `{"ok":false,"error":"field account_ref: expected string, got integer"}` |
| `userio.messenger.history` | unknown_extra | actionable_validation | `{"ok":false,"error":"field unknown_field: expected no additional fields; allowed: account_ref, conversation_id, limit, cursor, refresh"}` |
| `userio.messenger.history` | nonexistent_id | opaque_or_provider | `{"ok":false,"error":"account_not_found"}` |
| `userio.messenger.safe_action` | missing | actionable_validation | `{"ok":false,"error":"field account_ref: expected a required string"}` |
| `userio.messenger.safe_action` | wrong_type | actionable_validation | `{"ok":false,"error":"field account_ref: expected string, got integer"}` |
| `userio.messenger.safe_action` | unknown_extra | actionable_validation | `{"ok":false,"error":"field unknown_field: expected no additional fields; allowed: account_ref, conversation_id, source_message_id, action, payload, request_id"}` |
| `userio.messenger.safe_action` | nonexistent_id | actionable_validation | `{"ok":false,"error":"field action: expected a known value, got missing-id; allowed: react, typing"}` |
| `userio.messenger.button_click` | missing | actionable_validation | `{"ok":false,"error":"field account_ref: expected a required string"}` |
| `userio.messenger.button_click` | wrong_type | actionable_validation | `{"ok":false,"error":"field account_ref: expected string, got integer"}` |
| `userio.messenger.button_click` | unknown_extra | actionable_validation | `{"ok":false,"error":"field unknown_field: expected no additional fields; allowed: account_ref, conversation_id, source_message_id, row, column, button_text, request_id"}` |
| `userio.messenger.button_click` | nonexistent_id | scope_refusal | `{"ok":false,"error":"read_only_token"}` |
| `userio.messenger.propose` | missing | actionable_validation | `{"ok":false,"error":"field account_ref: expected a required string"}` |
| `userio.messenger.propose` | wrong_type | actionable_validation | `{"ok":false,"error":"field account_ref: expected string, got integer"}` |
| `userio.messenger.propose` | unknown_extra | actionable_validation | `{"ok":false,"error":"field unknown_field: expected no additional fields; allowed: account_ref, conversation_id, source_message_id, action, payload, request_id"}` |
| `userio.messenger.propose` | nonexistent_id | actionable_validation | `{"ok":false,"error":"field action: expected a known value, got missing-id; allowed: reply, edit, sticker, file"}` |
| `userio.messenger.dion_admin.propose` | missing | actionable_validation | `{"ok":false,"error":"field account_ref: expected a required string"}` |
| `userio.messenger.dion_admin.propose` | wrong_type | actionable_validation | `{"ok":false,"error":"field account_ref: expected string, got integer"}` |
| `userio.messenger.dion_admin.propose` | unknown_extra | actionable_validation | `{"ok":false,"error":"field unknown_field: expected no additional fields; allowed: account_ref, operation, payload, request_id"}` |
| `userio.messenger.dion_admin.propose` | nonexistent_id | actionable_validation | `{"ok":false,"error":"field operation: expected a known value, got missing-id; allowed: group_create, channel_create"}` |
| `userio.messenger.forum_topics.list` | missing | actionable_validation | `{"ok":false,"error":"field account_ref: expected a required string"}` |
| `userio.messenger.forum_topics.list` | wrong_type | actionable_validation | `{"ok":false,"error":"field account_ref: expected string, got integer"}` |
| `userio.messenger.forum_topics.list` | unknown_extra | actionable_validation | `{"ok":false,"error":"field unknown_field: expected no additional fields; allowed: account_ref, conversation_id, limit, offset"}` |
| `userio.messenger.forum_topics.list` | nonexistent_id | actionable_validation | `{"ok":false,"error":"stable_telegram_account_ref_required"}` |
| `userio.messenger.forum_topics.create` | missing | actionable_validation | `{"ok":false,"error":"field account_ref: expected a required string"}` |
| `userio.messenger.forum_topics.create` | wrong_type | actionable_validation | `{"ok":false,"error":"field account_ref: expected string, got integer"}` |
| `userio.messenger.forum_topics.create` | unknown_extra | actionable_validation | `{"ok":false,"error":"field unknown_field: expected no additional fields; allowed: account_ref, conversation_id, title, request_id"}` |
| `userio.messenger.forum_topics.create` | nonexistent_id | scope_refusal | `{"ok":false,"error":"read_only_token"}` |
| `userio.messenger.telegram_admin.create` | missing | actionable_validation | `{"ok":false,"error":"field account_ref: expected a required string"}` |
| `userio.messenger.telegram_admin.create` | wrong_type | actionable_validation | `{"ok":false,"error":"field account_ref: expected string, got integer"}` |
| `userio.messenger.telegram_admin.create` | unknown_extra | actionable_validation | `{"ok":false,"error":"field unknown_field: expected no additional fields; allowed: account_ref, operation, payload, request_id"}` |
| `userio.messenger.telegram_admin.create` | nonexistent_id | actionable_validation | `{"ok":false,"error":"field operation: expected a known value, got missing-id; allowed: group_create, channel_create"}` |
| `userio.messenger.telegram_admin.propose` | missing | actionable_validation | `{"ok":false,"error":"field account_ref: expected a required string"}` |
| `userio.messenger.telegram_admin.propose` | wrong_type | actionable_validation | `{"ok":false,"error":"field account_ref: expected string, got integer"}` |
| `userio.messenger.telegram_admin.propose` | unknown_extra | actionable_validation | `{"ok":false,"error":"field unknown_field: expected no additional fields; allowed: account_ref, operation, payload, request_id"}` |
| `userio.messenger.telegram_admin.propose` | nonexistent_id | actionable_validation | `{"ok":false,"error":"field operation: expected a known value, got missing-id; allowed: group_invite, group_remove, channel_delete"}` |
| `userio.messenger.get` | missing | actionable_validation | `{"ok":false,"error":"field action_id: expected a required string"}` |
| `userio.messenger.get` | wrong_type | actionable_validation | `{"ok":false,"error":"field action_id: expected string, got integer"}` |
| `userio.messenger.get` | unknown_extra | warning_ignored | `{"ok":false,"error":"action_not_found","warnings":["field unknown_field is unknown and was ignored; known: action_id"]}` |
| `userio.messenger.get` | nonexistent_id | opaque_or_provider | `{"ok":false,"error":"action_not_found"}` |
| `userio.messenger.approve` | missing | actionable_validation | `{"ok":false,"error":"field action_id: expected a required string"}` |
| `userio.messenger.approve` | wrong_type | actionable_validation | `{"ok":false,"error":"field action_id: expected string, got integer"}` |
| `userio.messenger.approve` | unknown_extra | actionable_validation | `{"ok":false,"error":"field unknown_field: expected no additional fields; allowed: action_id, expected_hash, confirm, question"}` |
| `userio.messenger.approve` | nonexistent_id | scope_refusal | `{"ok":false,"error":"read_only_token"}` |
| `userio.messages.prepare` | missing | actionable_validation | `{"ok":false,"error":"field text: expected a required string"}` |
| `userio.messages.prepare` | wrong_type | actionable_validation | `{"ok":false,"error":"field conversation_id: expected string, got integer"}` |
| `userio.messages.prepare` | unknown_extra | actionable_validation | `{"ok":false,"error":"field unknown_field: expected no additional fields; allowed: conversation_id, account_ref, identifier, text, entities, media, reply_to, request_id"}` |
| `userio.messages.prepare` | nonexistent_id | scope_refusal | `{"ok":false,"error":"read_only_token"}` |
| `userio.messages.send` | missing | actionable_validation | `{"ok":false,"error":"field draft_id: expected a required string"}` |
| `userio.messages.send` | wrong_type | actionable_validation | `{"ok":false,"error":"field draft_id: expected string, got integer"}` |
| `userio.messages.send` | unknown_extra | actionable_validation | `{"ok":false,"error":"field unknown_field: expected no additional fields; allowed: draft_id, confirm, expected_text, expected_chat_id, expected_attachments"}` |
| `userio.messages.send` | nonexistent_id | scope_refusal | `{"ok":false,"error":"read_only_token"}` |
| `userio.messages.schedule` | missing | actionable_validation | `{"ok":false,"error":"field draft_id: expected a required string"}` |
| `userio.messages.schedule` | wrong_type | actionable_validation | `{"ok":false,"error":"field draft_id: expected string, got integer"}` |
| `userio.messages.schedule` | unknown_extra | actionable_validation | `{"ok":false,"error":"field unknown_field: expected no additional fields; allowed: draft_id, confirm, expected_text, expected_chat_id, expected_attachments, schedule_date"}` |
| `userio.messages.schedule` | nonexistent_id | scope_refusal | `{"ok":false,"error":"read_only_token"}` |
| `userio.messages.scheduled_list` | missing | actionable_validation | `{"ok":false,"error":"field conversation_id: expected a required string"}` |
| `userio.messages.scheduled_list` | wrong_type | actionable_validation | `{"ok":false,"error":"field conversation_id: expected string, got integer"}` |
| `userio.messages.scheduled_list` | unknown_extra | actionable_validation | `{"ok":false,"error":"field unknown_field: expected no additional fields; allowed: conversation_id"}` |
| `userio.messages.scheduled_list` | nonexistent_id | scope_refusal | `{"ok":false,"error":"read_only_token"}` |
| `userio.messages.scheduled_edit` | missing | actionable_validation | `{"ok":false,"error":"field conversation_id: expected a required string"}` |
| `userio.messages.scheduled_edit` | wrong_type | actionable_validation | `{"ok":false,"error":"field conversation_id: expected string, got integer"}` |
| `userio.messages.scheduled_edit` | unknown_extra | actionable_validation | `{"ok":false,"error":"field unknown_field: expected no additional fields; allowed: conversation_id, message_id, expected_version, confirm, text, schedule_date"}` |
| `userio.messages.scheduled_edit` | nonexistent_id | actionable_validation | `{"ok":false,"error":"field message_id: expected integer, got missing-id"}` |
| `userio.messages.scheduled_cancel` | missing | actionable_validation | `{"ok":false,"error":"field conversation_id: expected a required string"}` |
| `userio.messages.scheduled_cancel` | wrong_type | actionable_validation | `{"ok":false,"error":"field conversation_id: expected string, got integer"}` |
| `userio.messages.scheduled_cancel` | unknown_extra | actionable_validation | `{"ok":false,"error":"field unknown_field: expected no additional fields; allowed: conversation_id, message_id, expected_version, confirm"}` |
| `userio.messages.scheduled_cancel` | nonexistent_id | actionable_validation | `{"ok":false,"error":"field message_id: expected integer, got missing-id"}` |
| `userio.profile_share.create` | missing | actionable_validation | `{"ok":false,"error":"field grantee_id: expected a required string"}` |
| `userio.profile_share.create` | wrong_type | actionable_validation | `{"ok":false,"error":"field grantee_id: expected string, got integer"}` |
| `userio.profile_share.create` | unknown_extra | actionable_validation | `{"ok":false,"error":"field unknown_field: expected no additional fields; allowed: grantee_id, account_ref, folder_id, peers"}` |
| `userio.profile_share.create` | nonexistent_id | actionable_validation | `{"ok":false,"error":"field folder_id: expected integer, got missing-id"}` |
| `userio.profile_share.revoke` | missing | actionable_validation | `{"ok":false,"error":"field share_id: expected a required string"}` |
| `userio.profile_share.revoke` | wrong_type | actionable_validation | `{"ok":false,"error":"field share_id: expected string, got integer"}` |
| `userio.profile_share.revoke` | unknown_extra | actionable_validation | `{"ok":false,"error":"field unknown_field: expected no additional fields; allowed: share_id"}` |
| `userio.profile_share.revoke` | nonexistent_id | scope_refusal | `{"ok":false,"error":"read_only_token"}` |
| `userio.profile_share.list` | missing | scope_refusal | `{"ok":false,"error":"read_only_token"}` |
| `userio.profile_share.list` | wrong_type | warning_ignored | `{"ok":false,"error":"read_only_token","warnings":["field wrong is unknown and was ignored; known: "]}` |
| `userio.profile_share.list` | unknown_extra | warning_ignored | `{"ok":false,"error":"read_only_token","warnings":["field unknown_field is unknown and was ignored; known: "]}` |
| `userio.profile_share.list` | nonexistent_id | scope_refusal | `{"ok":false,"error":"read_only_token"}` |
| `userio.profile_share.audit` | missing | actionable_validation | `{"ok":false,"error":"field share_id: expected a required string"}` |
| `userio.profile_share.audit` | wrong_type | actionable_validation | `{"ok":false,"error":"field share_id: expected string, got integer"}` |
| `userio.profile_share.audit` | unknown_extra | warning_ignored | `{"ok":false,"error":"read_only_token","warnings":["field unknown_field is unknown and was ignored; known: share_id"]}` |
| `userio.profile_share.audit` | nonexistent_id | scope_refusal | `{"ok":false,"error":"read_only_token"}` |
| `userio.profile_share.call` | missing | actionable_validation | `{"ok":false,"error":"field share_id: expected a required string"}` |
| `userio.profile_share.call` | wrong_type | actionable_validation | `{"ok":false,"error":"field share_id: expected string, got integer"}` |
| `userio.profile_share.call` | unknown_extra | actionable_validation | `{"ok":false,"error":"field unknown_field: expected no additional fields; allowed: share_id, operation, arguments"}` |
| `userio.profile_share.call` | nonexistent_id | scope_refusal | `{"ok":false,"error":"read_only_token"}` |
| `userio.calls.matrix.start` | missing | actionable_validation | `{"ok":false,"error":"field account_ref: expected a required string"}` |
| `userio.calls.matrix.start` | wrong_type | actionable_validation | `{"ok":false,"error":"field account_ref: expected string, got integer"}` |
| `userio.calls.matrix.start` | unknown_extra | actionable_validation | `{"ok":false,"error":"field unknown_field: expected no additional fields; allowed: account_ref, room_id, target, purpose, greeting, request_id, max_seconds, confirm"}` |
| `userio.calls.matrix.start` | nonexistent_id | scope_refusal | `{"ok":false,"error":"read_only_token"}` |
| `userio.calls.matrix.get` | missing | actionable_validation | `{"ok":false,"error":"field call_id: expected a required string"}` |
| `userio.calls.matrix.get` | wrong_type | actionable_validation | `{"ok":false,"error":"field call_id: expected string, got integer"}` |
| `userio.calls.matrix.get` | unknown_extra | warning_ignored | `{"ok":false,"error":"badly formed hexadecimal UUID string","warnings":["field unknown_field is unknown and was ignored; known: call_id"]}` |
| `userio.calls.matrix.get` | nonexistent_id | opaque_or_provider | `{"ok":false,"error":"badly formed hexadecimal UUID string"}` |
| `userio.calls.matrix.stop` | missing | actionable_validation | `{"ok":false,"error":"field call_id: expected a required string"}` |
| `userio.calls.matrix.stop` | wrong_type | actionable_validation | `{"ok":false,"error":"field call_id: expected string, got integer"}` |
| `userio.calls.matrix.stop` | unknown_extra | actionable_validation | `{"ok":false,"error":"field unknown_field: expected no additional fields; allowed: call_id"}` |
| `userio.calls.matrix.stop` | nonexistent_id | scope_refusal | `{"ok":false,"error":"read_only_token"}` |
| `userio.calls.telegram.start` | missing | actionable_validation | `{"ok":false,"error":"field account_ref: expected a required string"}` |
| `userio.calls.telegram.start` | wrong_type | actionable_validation | `{"ok":false,"error":"field account_ref: expected string, got integer"}` |
| `userio.calls.telegram.start` | unknown_extra | actionable_validation | `{"ok":false,"error":"field unknown_field: expected no additional fields; allowed: account_ref, target, purpose, greeting, request_id, max_seconds, confirm"}` |
| `userio.calls.telegram.start` | nonexistent_id | scope_refusal | `{"ok":false,"error":"read_only_token"}` |
| `userio.calls.telegram.get` | missing | actionable_validation | `{"ok":false,"error":"field call_id: expected a required string"}` |
| `userio.calls.telegram.get` | wrong_type | actionable_validation | `{"ok":false,"error":"field call_id: expected string, got integer"}` |
| `userio.calls.telegram.get` | unknown_extra | warning_ignored | `{"ok":false,"error":"badly formed hexadecimal UUID string","warnings":["field unknown_field is unknown and was ignored; known: call_id"]}` |
| `userio.calls.telegram.get` | nonexistent_id | opaque_or_provider | `{"ok":false,"error":"badly formed hexadecimal UUID string"}` |
| `userio.calls.telegram.stop` | missing | actionable_validation | `{"ok":false,"error":"field call_id: expected a required string"}` |
| `userio.calls.telegram.stop` | wrong_type | actionable_validation | `{"ok":false,"error":"field call_id: expected string, got integer"}` |
| `userio.calls.telegram.stop` | unknown_extra | actionable_validation | `{"ok":false,"error":"field unknown_field: expected no additional fields; allowed: call_id"}` |
| `userio.calls.telegram.stop` | nonexistent_id | scope_refusal | `{"ok":false,"error":"read_only_token"}` |
| `userio.calls.dion.start` | missing | actionable_validation | `{"ok":false,"error":"field account_ref: expected a required string"}` |
| `userio.calls.dion.start` | wrong_type | actionable_validation | `{"ok":false,"error":"field account_ref: expected string, got integer"}` |
| `userio.calls.dion.start` | unknown_extra | actionable_validation | `{"ok":false,"error":"field unknown_field: expected no additional fields; allowed: account_ref, room_id, isolated_tunnel, request_id, max_seconds, confirm"}` |
| `userio.calls.dion.start` | nonexistent_id | scope_refusal | `{"ok":false,"error":"read_only_token"}` |
| `userio.calls.dion.get` | missing | actionable_validation | `{"ok":false,"error":"field call_id: expected a required string"}` |
| `userio.calls.dion.get` | wrong_type | actionable_validation | `{"ok":false,"error":"field call_id: expected string, got integer"}` |
| `userio.calls.dion.get` | unknown_extra | warning_ignored | `{"ok":false,"error":"badly formed hexadecimal UUID string","warnings":["field unknown_field is unknown and was ignored; known: call_id"]}` |
| `userio.calls.dion.get` | nonexistent_id | opaque_or_provider | `{"ok":false,"error":"badly formed hexadecimal UUID string"}` |
| `userio.calls.dion.stop` | missing | actionable_validation | `{"ok":false,"error":"field call_id: expected a required string"}` |
| `userio.calls.dion.stop` | wrong_type | actionable_validation | `{"ok":false,"error":"field call_id: expected string, got integer"}` |
| `userio.calls.dion.stop` | unknown_extra | actionable_validation | `{"ok":false,"error":"field unknown_field: expected no additional fields; allowed: call_id"}` |
| `userio.calls.dion.stop` | nonexistent_id | scope_refusal | `{"ok":false,"error":"read_only_token"}` |
| `userio.meetings.telemost.start` | missing | actionable_validation | `{"ok":false,"error":"field url: expected a required string"}` |
| `userio.meetings.telemost.start` | wrong_type | actionable_validation | `{"ok":false,"error":"field url: expected string, got integer"}` |
| `userio.meetings.telemost.start` | unknown_extra | actionable_validation | `{"ok":false,"error":"field unknown_field: expected no additional fields; allowed: url, request_id, max_seconds"}` |
| `userio.meetings.telemost.start` | nonexistent_id | scope_refusal | `{"ok":false,"error":"read_only_token"}` |
| `userio.meetings.telemost.get` | missing | actionable_validation | `{"ok":false,"error":"field meeting_id: expected a required string"}` |
| `userio.meetings.telemost.get` | wrong_type | actionable_validation | `{"ok":false,"error":"field meeting_id: expected string, got integer"}` |
| `userio.meetings.telemost.get` | unknown_extra | warning_ignored | `{"ok":false,"error":"badly formed hexadecimal UUID string","warnings":["field unknown_field is unknown and was ignored; known: meeting_id"]}` |
| `userio.meetings.telemost.get` | nonexistent_id | opaque_or_provider | `{"ok":false,"error":"badly formed hexadecimal UUID string"}` |
| `userio.meetings.telemost.stop` | missing | actionable_validation | `{"ok":false,"error":"field meeting_id: expected a required string"}` |
| `userio.meetings.telemost.stop` | wrong_type | actionable_validation | `{"ok":false,"error":"field meeting_id: expected string, got integer"}` |
| `userio.meetings.telemost.stop` | unknown_extra | actionable_validation | `{"ok":false,"error":"field unknown_field: expected no additional fields; allowed: meeting_id"}` |
| `userio.meetings.telemost.stop` | nonexistent_id | scope_refusal | `{"ok":false,"error":"read_only_token"}` |
| `userio.diagnostic.create` | missing | actionable_validation | `{"ok":false,"error":"field request_id: expected a required string"}` |
| `userio.diagnostic.create` | wrong_type | actionable_validation | `{"ok":false,"error":"field request_id: expected string, got integer"}` |
| `userio.diagnostic.create` | unknown_extra | actionable_validation | `{"ok":false,"error":"field unknown_field: expected no additional fields; allowed: request_id, title, actor_ref"}` |
| `userio.diagnostic.create` | nonexistent_id | scope_refusal | `{"ok":false,"error":"read_only_token"}` |
| `userio.diagnostic.get` | missing | actionable_validation | `{"ok":false,"error":"field conversation_id: expected a required string"}` |
| `userio.diagnostic.get` | wrong_type | actionable_validation | `{"ok":false,"error":"field conversation_id: expected string, got integer"}` |
| `userio.diagnostic.get` | unknown_extra | warning_ignored | `{"ok":false,"error":"read_only_token","warnings":["field unknown_field is unknown and was ignored; known: conversation_id"]}` |
| `userio.diagnostic.get` | nonexistent_id | scope_refusal | `{"ok":false,"error":"read_only_token"}` |
| `userio.diagnostic.message` | missing | actionable_validation | `{"ok":false,"error":"field conversation_id: expected a required string"}` |
| `userio.diagnostic.message` | wrong_type | actionable_validation | `{"ok":false,"error":"field conversation_id: expected string, got integer"}` |
| `userio.diagnostic.message` | unknown_extra | actionable_validation | `{"ok":false,"error":"field unknown_field: expected no additional fields; allowed: conversation_id, request_id, body, direction"}` |
| `userio.diagnostic.message` | nonexistent_id | scope_refusal | `{"ok":false,"error":"read_only_token"}` |
| `userio.messenger.question.acquire` | missing | actionable_validation | `{"ok":false,"error":"field event_seq: expected a required integer"}` |
| `userio.messenger.question.acquire` | wrong_type | actionable_validation | `{"ok":false,"error":"field event_seq: expected integer, got wrong"}` |
| `userio.messenger.question.acquire` | unknown_extra | actionable_validation | `{"ok":false,"error":"field unknown_field: expected no additional fields; allowed: event_seq, revision, request_id, ttl, pending_question, card_id"}` |
| `userio.messenger.question.acquire` | nonexistent_id | scope_refusal | `{"ok":false,"error":"read_only_token"}` |
| `userio.messenger.question.renew` | missing | actionable_validation | `{"ok":false,"error":"field event_seq: expected a required integer"}` |
| `userio.messenger.question.renew` | wrong_type | actionable_validation | `{"ok":false,"error":"field event_seq: expected integer, got wrong"}` |
| `userio.messenger.question.renew` | unknown_extra | actionable_validation | `{"ok":false,"error":"field unknown_field: expected no additional fields; allowed: event_seq, revision, lease_token, epoch, request_id, ttl"}` |
| `userio.messenger.question.renew` | nonexistent_id | scope_refusal | `{"ok":false,"error":"read_only_token"}` |
| `userio.messenger.question.pause` | missing | actionable_validation | `{"ok":false,"error":"field event_seq: expected a required integer"}` |
| `userio.messenger.question.pause` | wrong_type | actionable_validation | `{"ok":false,"error":"field event_seq: expected integer, got wrong"}` |
| `userio.messenger.question.pause` | unknown_extra | actionable_validation | `{"ok":false,"error":"field unknown_field: expected no additional fields; allowed: event_seq, revision, request_id"}` |
| `userio.messenger.question.pause` | nonexistent_id | scope_refusal | `{"ok":false,"error":"read_only_token"}` |
| `userio.messenger.question.handoff` | missing | actionable_validation | `{"ok":false,"error":"field event_seq: expected a required integer"}` |
| `userio.messenger.question.handoff` | wrong_type | actionable_validation | `{"ok":false,"error":"field event_seq: expected integer, got wrong"}` |
| `userio.messenger.question.handoff` | unknown_extra | actionable_validation | `{"ok":false,"error":"field unknown_field: expected no additional fields; allowed: event_seq, revision, request_id, target_holder"}` |
| `userio.messenger.question.handoff` | nonexistent_id | actionable_validation | `{"ok":false,"error":"field target_holder: expected a known value, got missing-id; allowed: dot, manager"}` |
| `userio.messenger.question.resume` | missing | actionable_validation | `{"ok":false,"error":"field event_seq: expected a required integer"}` |
| `userio.messenger.question.resume` | wrong_type | actionable_validation | `{"ok":false,"error":"field event_seq: expected integer, got wrong"}` |
| `userio.messenger.question.resume` | unknown_extra | actionable_validation | `{"ok":false,"error":"field unknown_field: expected no additional fields; allowed: event_seq, revision, request_id, ttl"}` |
| `userio.messenger.question.resume` | nonexistent_id | scope_refusal | `{"ok":false,"error":"read_only_token"}` |
| `userio.messenger.question.result_saved` | missing | actionable_validation | `{"ok":false,"error":"field event_seq: expected a required integer"}` |
| `userio.messenger.question.result_saved` | wrong_type | actionable_validation | `{"ok":false,"error":"field event_seq: expected integer, got wrong"}` |
| `userio.messenger.question.result_saved` | unknown_extra | actionable_validation | `{"ok":false,"error":"field unknown_field: expected no additional fields; allowed: event_seq, revision, lease_token, epoch, request_id, result_ref"}` |
| `userio.messenger.question.result_saved` | nonexistent_id | scope_refusal | `{"ok":false,"error":"read_only_token"}` |
| `userio.messenger.question.reconcile` | missing | actionable_validation | `{"ok":false,"error":"field event_seq: expected a required integer"}` |
| `userio.messenger.question.reconcile` | wrong_type | actionable_validation | `{"ok":false,"error":"field event_seq: expected integer, got wrong"}` |
| `userio.messenger.question.reconcile` | unknown_extra | actionable_validation | `{"ok":false,"error":"field unknown_field: expected no additional fields; allowed: event_seq, revision, request_id"}` |
| `userio.messenger.question.reconcile` | nonexistent_id | scope_refusal | `{"ok":false,"error":"read_only_token"}` |
| `userio.messenger.question.complete` | missing | actionable_validation | `{"ok":false,"error":"field event_seq: expected a required integer"}` |
| `userio.messenger.question.complete` | wrong_type | actionable_validation | `{"ok":false,"error":"field event_seq: expected integer, got wrong"}` |
| `userio.messenger.question.complete` | unknown_extra | actionable_validation | `{"ok":false,"error":"field unknown_field: expected no additional fields; allowed: event_seq, revision, lease_token, epoch, request_id"}` |
| `userio.messenger.question.complete` | nonexistent_id | scope_refusal | `{"ok":false,"error":"read_only_token"}` |
| `userio.messenger.question.audit` | missing | actionable_validation | `{"ok":false,"error":"field event_seq: expected a required integer"}` |
| `userio.messenger.question.audit` | wrong_type | actionable_validation | `{"ok":false,"error":"field event_seq: expected integer, got wrong"}` |
| `userio.messenger.question.audit` | unknown_extra | warning_ignored | `{"ok":false,"error":"read_only_token","warnings":["field unknown_field is unknown and was ignored; known: event_seq"]}` |
| `userio.messenger.question.audit` | nonexistent_id | scope_refusal | `{"ok":false,"error":"read_only_token"}` |
