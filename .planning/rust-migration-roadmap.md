# UserIO: staged Rust migration

Owner requirement, 2026-12-29. New runtime is Rust; isolate deterministic
transformations from effects, retain a language-neutral account-scoped
connector contract. This is an incremental migration of owned runtime,
not a bulk rewrite of working UI, provider libraries or stored data.

The existing source-local removal markers are the hard deadlines.
`tests/test_remove_after.py` reports the exact file and line on the day
after the declared date; both the normal test suite and image build
enforce it. A red check is a concrete coding task: implement and verify
the replacement, then remove the obsolete route and its marker. Do not
merely extend dates or delete markers to restore green. Never delete a
working capability without parity or the owner's explicit product decision.

## Six independent lanes

| Lane | Plan |
| --- | --- |
| Connector routing | [Existing unification plan](connector-unification.md) |
| Core, commands, transactions | [Core](rust-migration-core.md) |
| Messenger providers, groups, history, media | [Messenger](rust-migration-messenger.md) |
| File/draft/API boundaries | [API and files](rust-migration-api-files.md) |
| Mail transport/receipts | [Mail](rust-migration-mail.md) |
| Voice, calls, archive and transcription | [Voice](rust-migration-voice.md) |
| Search, queues, workers | [Workers](rust-migration-workers.md) |

## Dependencies and acceptance

1. Unify persisted account identity and capability routing first (Jan 10–24).
   Legacy paths are not fallback after a failed external mutation.
2. Introduce deterministic domain transitions and stable durable
   request identities, with authoritative read-counteroperations.
   Establish common storage and format parity before changing owners;
   do not create two active writers or lose checkpoint/receipt history.
3. Migrate independent connector and worker implementations behind that
   contract in the dated increments from January through April. Use real
   protocol boundaries with isolated fixtures, not live personal accounts.
4. Only then retire the redundant Python/Node routes and runtime
   entrypoints. Existing separately useful components, browser UI and
   external protocol dependencies stay until a justified replacement
   passes equivalent tests. The separate old single-index semantic
   retirement already carries its own date and is not changed here.
5. A migration step is done only when parity, ownership, secure failure
   handling, previously accepted behaviour and rollback are demonstrated.
   Any authorized production cutover checks actual revision, data
   continuity and a narrow smoke. Do not interpret an expired marker as
   approval for downtime, credential or access changes.

One logical delivery: independent local worktrees at a pinned base, local
focused RED/GREEN tests, exact source commits, one integration branch and
one full hosted CI on the final candidate. Preserve normal protected merge
and autocompletion. Do not trigger CI for each agent's intermediate commit.

This roadmap is a living inventory of identified retirement boundaries,
not evidence that the new runtime implementations or production migration
are already complete. Newly identified legacy paths must receive concrete
replacement criteria and a deadline, not an unbounded TODO.

## Independent MCP adapters (owner direction)

The owner clarified the desired design: implement **one reusable MCP facade** over the existing language-neutral HTTP/JSON connector contract. The facade discovers capabilities, translates generic MCP tool calls to the exact contract operations, and translates structured results/errors back. Each provider can be configured as a separately usable MCP instance of that same facade; no per-provider MCP implementation, duplicated business logic or second provider session. Providers keep native transport behind the HTTP/JSON binding and implement the same capability/readback DTOs. A new connector should need registration/configuration and conformance tests, not changes to the facade or core dispatch. UserIO remains the aggregator and account authority: scopes apply before dispatch, one owner per live provider session, exact request identity and authoritative reads, no extra privilege from discovery. Test each MCP with an isolated account and synthetic client, then test its composition in UserIO; publish standalone adapter artifacts only after separate authorization. ChatGPT already mainly executes in Agent Herder: first prove which old CDP/Web consumers remain, and prefer a thin Herder-backed connector or retirement of unused routes to a redundant full rewrite. The common interface and account ownership still apply. Do not interpret this direction as permission to expose credentials, change live access, connect extra accounts, or enable unrelated network listeners.
