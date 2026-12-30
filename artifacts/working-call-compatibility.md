# Compatibility of 30 ordinary read calls

Calls: 30; calls successful on parent: 11; regressions on branch: 0.

| # | Tool | Parent | Branch | Arguments |
|---:|---|---|---|---|
| 1 | `search` | None | None | `{"query": "missing-id"}` |
| 2 | `fetch` | False | False | `{"id": "missing-id"}` |
| 3 | `userio.channels.list` | True | True | `{}` |
| 4 | `userio.channels.search` | False | False | `{}` |
| 5 | `userio.channels.read` | False | False | `{}` |
| 6 | `userio.workspace.poll` | True | True | `{}` |
| 7 | `userio.workspace.claim_log` | False | False | `{"event_seq": 1}` |
| 8 | `userio.workspace.exclusions.list` | True | True | `{}` |
| 9 | `userio.workspace.policy.get` | True | True | `{}` |
| 10 | `userio.workspace.policy.chats.list` | True | True | `{}` |
| 11 | `userio.workspace.policy.evaluate` | False | False | `{"conversation_id": "missing-id"}` |
| 12 | `userio.workspace.triage.get` | True | True | `{}` |
| 13 | `userio.inbox.list_new` | True | True | `{}` |
| 14 | `userio.conversation.get` | True | True | `{"conversation_id": "missing-id"}` |
| 15 | `userio.accounts.list` | True | True | `{}` |
| 16 | `userio.accounts.add` | True | True | `{}` |
| 17 | `userio.messenger.events` | False | False | `{"account_ref": "missing-id"}` |
| 18 | `userio.messenger.capabilities` | False | False | `{"account_ref": "missing-id"}` |
| 19 | `userio.messenger.get` | False | False | `{"action_id": "missing-id"}` |
| 20 | `userio.profile_share.list` | False | False | `{}` |
| 21 | `userio.profile_share.audit` | False | False | `{"share_id": "missing-id"}` |
| 22 | `userio.calls.matrix.get` | False | False | `{"call_id": "missing-id"}` |
| 23 | `userio.calls.telegram.get` | False | False | `{"call_id": "missing-id"}` |
| 24 | `userio.calls.dion.get` | False | False | `{"call_id": "missing-id"}` |
| 25 | `userio.meetings.telemost.get` | False | False | `{"meeting_id": "missing-id"}` |
| 26 | `userio.diagnostic.get` | False | False | `{"conversation_id": "missing-id"}` |
| 27 | `userio.messenger.question.audit` | False | False | `{"event_seq": 1}` |
| 28 | `search` | None | None | `{"query": "missing-id"}` |
| 29 | `fetch` | False | False | `{"id": "missing-id"}` |
| 30 | `userio.channels.list` | True | True | `{}` |
