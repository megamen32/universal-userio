# Modular CI: run affected modules first, retain full release proof

Owner requirement, 2026-12-29: small changes should not rerun approximately
three thousand tests indiscriminately. Make tests and CI organized by
module/dependencies while preserving shared-contract and integration safety.
This is a migration plan only, based on local commit
`c2221b128b093c4dd65c0425f4debcf0266a5b6c`; no workflow changes are made here.

## Current behavior and waste

- `.github/workflows/public-build.yml:5-37` triggers on every PR, main
  push and manual dispatch. Its Python job installs all extras, ffmpeg and
  archive helper, then runs `python -m pytest -q -n auto` over the whole
  suite. `pyproject.toml` uses `testpaths=["tests"]`. At the inspected
  commit Git tracks 325 `tests/test_*.py` files, 378 files below tests
  and 193 Python files under src; actual collected test cases are not
  counted here.
- `public-build.yml:39-48` also builds web for every trigger. The existing
  image gate at lines 50-83 avoids some PR image builds by path diff; it
  does not select Python tests. Preserve that useful gate, improve it only
  with dependency evidence, and retain full image checks for integrated
  releases.
- Separate offline workflows already run explicit pytest subsets:
  `connector-live-history.yml`, `dion-live-history.yml`,
  `history-routing-completion.yml`, `local-history-bindings.yml`,
  `max-connector.yml`, `mirror-history-binding.yml`,
  `relay-history-binding.yml`, `vk-live-history.yml`.
  Their broad `src/universal_userio/**` path triggers cause many to run
  on even unrelated backend edits. Some repeat tests such as
  `test_connector_live_history_external.py`, `test_messenger_max.py`,
  `test_store_write_hotspots_sol.py`. These are offline suites despite
  "live history" in the filename. Do not remove them until their exact
  case/fixture coverage has a replacement in the common CI matrix.
- Narrower existing gates already cover Telegram Rust, session host,
  archive, local OCR, browser deep links, matrix terminal/media/bridge and
  plugin packaging. They also contain native fixtures/artifact steps
  that a pytest-only selector would miss. `new-file-limits.yml`,
  `no-credentials.yml` and the removal-date scan in
  `backend-image-artifact.yml` are global policy, never optional.
- `tests/conftest.py` sets a speech warmup env and a voice module sys.path;
  tests use fixtures imported from other test modules. A module selector
  cannot be a filename substring heuristic.

## One test manifest, one auditable selector

Create a versioned `ci/test-modules.toml` (proposed path) and a small
deterministic selector `tools/select_tests.py` (proposed path). Reuse one
language-neutral module graph across Python, Rust, JS and image workflows.
Each module records owned source/globs, tests (whole files, node IDs only
when indispensable), dependency edges, fixture/helper paths, special
runner/setup/artifact commands, and boundary/smoke suites. Use explicit
contract edges for runtime registry/plugins, SQL/storage, protocol/schema
and generated source, plus static import-derived edges from Python AST,
relative imports, test-to-test imports and package references. Resolve Rust
Cargo dependency graph via locked metadata and JS imports/config/lock;
unknown dynamic dependencies remain declared or conservatively full.
Do not infer safety merely from module naming or directory proximity.

Seed groups below are illustrative audited anchors, not an exhaustive map.
Every tracked test/source asset must be assigned, declared shared or
explicitly classified non-runtime. A test can belong to multiple groups;
dedupe identical invocations only when environment, extra deps, fixture
mode and build artifacts are equivalent.

| Module | Source and case anchors | Always follow dependent boundaries |
|---|---|---|
| Accounts/auth/access | account onboarding/config, `token_permissions.py`, `scoped_permissions.py`, OAuth; `test_account_onboarding.py`, `test_scoped_permissions.py`, `test_oauth.py` | Authentication and grant policy fan out to HTTP, MCP, all connector and write/read contract suites; broad/full trigger. |
| Persistence and durable effects | `store.py`, common core storage/journal/migrations, `connector_effects.py`; `test_store_write_hotspots_sol.py`, `test_connector_effects.py`, `test_messenger_mutation_reconciliation.py` | All consumers, schema migration, idempotent retry/readback and source/tenant fences; broad/full trigger. |
| Shared connector SDK/registry | `src/userio_adapter_sdk/**`, `connector_contract.py`, common Rust DTO/ABI; `test_connector_contract_external.py`, `test_connector_unified_routes.py`, `test_connector_live_history_external.py` | Every registered adapter, native fixtures, API projections and transport; broad/full trigger. |
| Files/drafts/media | `messenger_uploads.py`, `draft_status.py`, `mcp_files.py`, attachment and media helpers; `test_messenger_uploads.py`, `test_draft_counter_read.py`, `test_mcp_files.py`, `test_http_api_max_attachments.py`, `test_http_api_telegram_attachments.py`, `test_messenger_attachment_download.py` | Shared journal/auth change expands to broad; otherwise upload/draft/attachment boundary and web recovery tests. OCR fixture/worker special job only when affected. |
| HTTP/MCP/SDK transport | `http_api.py`, `mcp_http.py`, `mcp_transport.py`, public catalog/dispatcher; `test_http_api.py`, `test_mcp_surface.py`, `test_mcp_consumer_visibility.py`, `test_web_session_bridge.py` | Public contract/schema change selects consumers and browser; common transport/auth permission change broad/full. |
| History/search/embedding | `semantic_index.py`, semantic search and routing code; `test_history_search.py`, `test_semantic_fingerprint.py`, `test_semantic_response_identity.py`, `test_semantic_write_hotspot.py` | Stored-history projection, connector source/scope and search API; DB/global contract fan out. |
| Provider modules | Telegram, MAX, VK, Dion, Matrix message, WhatsApp, Gmail/mail, ChatGPT, SMS/Yandex, etc.; `test_max_wire.py`, `test_messenger_max.py`, `test_vk_history_connector.py`, `test_dion_sync_restart.py` etc. | Per-provider adapter/protocol cases plus common write/read and registry integration, only affected provider-specific native runner; broad when common contracts change. |
| Telegram Rust/native/relay | `connectors/telegram-grammers/**`, `connectors/telegram-session-host/**`, `deploy/telegram-qr-connector/**`; existing Cargo and JS/native jobs | Rust locked build/test, native fixtures and Python consumers, relay parity. Preserve release artifact hash checks; do not compile on production nodes. |
| Voice/calls/meetings/archive | voice worker, MatrixRTC, Telemost, cellular; `test_matrix_calls.py`, `test_matrix_fixture_receipts.py`, `test_agentcall_archive_readback.py` | Separate transport and archive helper tests; no real calls, only isolated fixture/Matrix test scope. Cross-channel schema or account boundary selects broad. |
| Browser and plugins | `web/universal-userio-web/**`, browser extensions/plugin package, respective TS/JS unit and deep-link E2E | Build/test affected UI/module and public REST/MCP contract consumers. UI-only leaf does not trigger unrelated server/provider cases unless API/shared assets change. |
| Build, packaging and global policy | root manifests/lockfiles, Dockerfile, compose, workflow/test harness, release helpers | Required policy checks every candidate; changes to toolchain, dependencies, shared test setup or selector trigger broad/full; affected container matrix and release artifacts preserved. |

## Selection and failure behavior

For each candidate, resolve exact tested head and comparison base. PR:
compare trusted base/merge-base and actual candidate merge tree; merge queue:
compare queued combined candidate against target base. Push: before/head;
manual/schedule/integrated release: full. Use Git name-status -z (renames
include both old and new path; deleted sources/tests use base graph; added
sources/test assets use head graph). Never trust paths supplied in issue text,
PR metadata lists truncated by API, or a shallow clone without base. Missing
history/ref, malformed/unmapped change, parser or manifest failure, generated
unknown source, shared config/lock or global dependency => FULL with explicit
reason. Do not run arbitrary commands built from changed paths: emit
validated manifest IDs and argv, not shell expressions.

Algorithm: union affected source/test/fixture modules from both graph
versions, reverse-transitive dependency closure, include each selected
module's boundary tests and runtime prerequisites, global smoke and policy
checks, deduplicate compatible exact invocations. Shared/auth/permission,
storage/migration, SDK/registry, core mutation/reconciliation and schema,
test harness/selector/runner changes intentionally widen to broad/full.
Test-only changes run changed tests and dependents/importers of their fixture;
new or deleted tests cannot silently remove coverage. Documentation-only
path must be an explicitly allowlisted non-runtime path, never an arbitrary
extension; docs that generate schemas or runtime data trigger affected tests.
Policy tests always run; empty selection is accepted only with a recorded
docs-only proof and required smoke. Otherwise no selection => full or failure.

Produce machine-readable artifact with base/head, graph/manifest digest,
all paths including old/new rename, selected modules and exact tests/jobs,
why each selected, skipped groups and reason, broad/full causes, expected
setup/extras/artifacts. A single always-scheduled required aggregator
checks actual matrix results, candidate SHA and completeness against this
manifest. Selected jobs cancelled, skipped, missing, timed out, failed,
zero collected unexpectedly, stale SHA, wrong fixture binary or no artifact
are non-green; never mark "not run" as passed. Path-filtered workflow
job presence is not the required gate; consolidate required interfaces
only after parity and branch protection updated through owner's policy.
No automatic spend-limit increase, no real account writes or calls in CI.

## Migration stages

1. **Inventory and shadow.** Enumerate all current test invocations,
   fixtures and tools from existing workflows in the manifest; assign
   every tracked test and source. Capture test collection IDs using current
   hosted environment, timing/runner minutes, and duplicated setup.
   Add the selector+tests in shadow mode only, always run current full
   suite. Report candidate subset vs actual collected/failure cases and
   exact skipped reasons. Verify cross-boundary obligations with module
   owners. No permission or required-check relaxations.
2. **Deduplicate and isolate.** Convert already-covered offline checks
   into reusable per-module matrix commands with pinned same dependencies,
   native fixture setups, hard timeout and artifacts. Use existing
   path-filtered workflows unchanged until matrix case parity is proved,
   then consolidate redundant execution. Gradually refactor tests into
   explicit module markers/directories while preserving old node IDs or
   an audited mapping, shared fixture modules and broadly scoped contract
   tests. Keep every distinct environment/fixture mode where meaningful.
3. **Enable selected PR CI.** After shadow acceptance, local leaf/module
   PR runs affected groups and always-on policy/boundary checks; full
   candidate remains mandatory on shared triggers. Selected mode can
   always be manually escalated to full. Stable required aggregation
   prevents conditional job skip from satisfying merge. No code change
   may weaken its own selector/check without broad/full run; use protected
   branch-reviewed policy for manifest/selector changes.
4. **Integrated proof.** Full suite on release candidate/integration
   branch at exact assembled head, with full Rust, Python, JS/browser,
   container/artifact and provider fixture compatibility appropriate to
   release. Nightly/scheduled full suite on protected branch, full on
   release/manual and re-run after failed full. Enable merge-queue full
   candidate gate where available, or a protected merge-train combined
   candidate full verification before merging a batch; one test run for
   multiple independent verified PRs rather than every leaf edit. Never
   ship a new SHA solely from an old full run. Main push runs necessary
   selected/mandatory checks and triggers full when broad or not covered
   by exact integrated proof; a scheduled/main full failure blocks release
   and further batch promotion until repaired. Deploy/publish uses artifact
   bound to exact full-green candidate, not a mutable tag.
5. **Measure and adjust, not weaken.** Compare baseline vs selected mode
   runner minutes, wall time, duplicate test counts, module coverage and
   escaped failures. Target small leaf changes selecting only genuinely
   affected modules; no numerical savings target until shadow evidence.
   Track misses and add manifest edge/regression; when selector misses a
   failure, immediately switch affected scope/full trigger back, diagnose,
   and rerun protected candidate. Restore current full CI if aggregation
   or graph becomes unreliable.

## Tests for the selector itself (no production effects)

Deterministic synthetic Git fixture, two manifest/graph revisions and
fake runner event receipts; no external provider/account. Assert exact
expected selection and explicit reasons:

- leaf file and multi-module change => union/reverse closure/contract;
  unrelated modules excluded; code + test changes dedupe compatible jobs.
- shared permission, schema, SQLite migrations, connector SDK, conftest,
  lockfile, image recipe, workflow, selector source or test manifest =>
  required broad/full; report the cause.
- changed shared test helper/fixture => all importing/declared consumers;
  a dynamic import/plugin registration not mapped => full, never absent.
- rename/deletion and added test/source use both path sides and graphs;
  root unknown file/unmapped module, missing merge base, malformed output
  or truncated diff => full; duplicate paths and unusual valid names safe.
- explicit pure docs-only => global smoke/policy plus recorded proof;
  a generated contract doc or unknown text extension not classified docs.
- Cargo/JS dependency, native fixture binary, image release-revision or
  package lock => correct runner/build/artifacts and downstream consumers;
  a Python leaf does not drag unrelated Rust/web setup.
- merge-queue combined diff, push, integrated release/manual/nightly,
  rebase/stale base => exact candidate and appropriate full gate.
- aggregator rejects missing/skipped/cancelled jobs, stale hash or
  mismatched graph, empty collection, partial receipt, failed selected
  subset or missing broad/full proof. One full success on different SHA
  is never proof of candidate readiness.
- shadow historical PR replay + deliberately failing test in affected
  closure proves selector detects it; injected missing dependency must
  trigger shadow discrepancy/full fallback before rollout. Keep shadow
  comparison sample during ongoing scheduled full runs.

Migration acceptance: manifest coverage audit, selector tests red→green,
at least one representative replay for each module type and shared
trigger, selected-vs-full shadow report with no unexplained omissions,
verified exact-head required aggregation/merge/release gates and owner
approval to change required checks. This document does not claim that CI
has already been changed, collected, run or sped up.

## Prototype evidence: second explicit mapping pass (shadow only)

The local prototype uses `ci/test-modules.toml` and
`tools/select_tests.py`; it does not activate any workflow. Its
`--audit-python` option parses tracked source and test text (not imports or
test execution) and checks observed static/literal import edges, test-fixture
importers, unclassified source importers, and relevant unresolved dynamic
loaders. Recognized shared source importers are explicit boundary stops:
their direct tests are checked, and a change to the shared source itself
always requires full. This is only lower-bound evidence, not a complete
runtime dependency graph. Production activation still needs both base/head
graphs, per-language/native runner coverage, shadow comparison and exact
candidate aggregation described above.

Source-level conservative decisions from inspected imports:
- MAX wire codec is pure; its direct max_client consumer reaches native
  adapter/account/ingress/runtime, so include the observed MAX fixtures,
  MAX connector and file/HTTP/common-history boundaries. Changes to the
  mixed auth/effect max_client module itself still require full.
- Telegram media descriptor and DION parser have direct synthetic imports;
  retain native/media/history boundaries. VK credential/native mutation
  code, DION crypto/auth and Matrix crypto remain full.
- Voice projection imports into session MCP and dynamic test file loaders;
  include the observed voice fixture users. Voice recording/transcription,
  STT provider key/route selection, runtime/bridge and session MCP remain
  full. Archive ingress and bridge tests include the shared mount/readback
  and cross-call handover fixture consumers.
- File staging/readback tests now include direct HTTP/task mandate, OCR,
  history/search and provider attachment consumers. A changed shared
  boundary test selects every module naming it; it is not owned exclusively
  by the test's filename.

Second pass inventory: 326 tracked Python test files (prototype test
included), 73 explicitly selected vs 24 before, 253 still full; 193
tracked source Python files, 20 explicitly selected vs 15 before, 173
full. All tracked paths classified; no missing exact referenced test
paths. Counts are file assignments, not collected cases or savings.
The final MAX wire sample passes the Python import audit with 21 selected
test files and 535 tracked Python texts examined. Telegram pure descriptor
and secretary projection pass the audit with 7 and 13 selected files
respectively, while a Gmail sent-reconciliation change (14 in the basic
manifest) expands to full because the observed reachability crosses
unmapped/shared runtime sources and missing/dynamic test consumers.
Shared connector contract remains full. This intentionally rejects a
seemingly attractive but unproven mail-only shortcut.

Selector synthetic tests include missing fixture-consumer detection,
relevant dynamic import fallback, shared and renamed/unmapped path cases,
and one provider/voice boundary selection. No actual product suite,
workflow, provider effect or release was run by this prototype.

## Hosted-runner setup and duplicate triggers (follow-up, 2026-12-29)

### Evidence before optimization

Read-only GitHub Actions metadata at 2026-12-28 23:35:04 UTC. Public-build
run 52405862637, tests job 162105519606, exact head
`e607bfe0d304be198670b0e9ccea691d925e9b95`: job started 23:24:53;
the combined "Install what the tests take from the system" step started
23:24:57 and remained in progress after 10m07s. Archive helper, pip and
pytest had not started. The workflow was created 23:11:07, so roughly
13m46s also elapsed before this job started (queue/orchestration, not test
execution). `gh run view --job ... --log` returned "job ... is still in
progress; logs will be available when it is complete." The combined step
contains apt update, ffmpeg install and namespace sysctl. The observed delay
cannot yet be attributed to one command, an apt mirror, locks or the
runner; no assumption about the cause is justified without the completed log.

Comparable public-build jobs, seconds from recorded step boundaries:

| Run / tests job | apt+sysctl | Rust archive helper | pip | pytest |
|---|---:|---:|---:|---:|
| 52401453009 / 162090679140 (green) | 14 | 17 | 42 | 109 |
| 52401672786 / 162091438137 (test failure) | 13 | 16 | 42 | 119 |
| 52404637248 / 162101450770 (cancelled) | 20 | 16 | 39 | 92 before cancellation |

These small samples show the >10m setup is anomalous; they do not establish
typical percentiles, prove a mirror fault, or estimate aggregate savings.
Reproduce without starting a workflow:

```sh
gh api repos/megamen32/universal-userio/actions/jobs/162105519606 \
  -q '{id,run_id,head_sha,status,conclusion,started_at,completed_at,steps}'
gh api 'repos/megamen32/universal-userio/actions/runs/52401453009/jobs?per_page=100' \
  -q '.jobs[]|select(.name=="tests")|{id,started_at,completed_at,steps}'
gh api 'repos/megamen32/universal-userio/actions/runs?head_sha=e607bfe0d304be198670b0e9ccea691d925e9b95&per_page=100' \
  -q '{total_count,workflows:[.workflow_runs[]|{name,event,status,conclusion,id}]}'
```

The last query returned 19 runs for that head: one public clone builds PR
run, two policy PR runs, and eight identical **workflow names running on both
push and pull_request** (16 runs): connector live history, Dion live
history, history routing completion, local history bindings, MAX offline
connector, mirror history binding, relay history binding, VK live history.
All sixteen were successful by the snapshot. Each uses a broad
`src/universal_userio/**` trigger. This is proven duplicate scheduling for
the same commit, although some push/PR checkout trees or required contexts
can differ and equivalence must be demonstrated before consolidation.

### Small, separately reviewable implementation steps

1. **Split and instrument the existing combined step first.** Pin hosted
   runner family `ubuntu-24.04` instead of floating `ubuntu-latest` after
   checking existing fixture compatibility; record actual runner image
   revision, OS/arch, Python minor and tool versions (runner family is not an
   immutable image digest). Keep existing action SHA pins. Log start/end and
   bounded named phases for tool preflight, apt update, install, ffmpeg
   verification, namespace probe and Rust/pip setup. Print version/package
   and timings only, never environment variables or credentials.
2. **Preflight before apt.** Verify installed ffmpeg version and a small
   deterministic PCM resampling/transcoding smoke using the same required
   mode as `tests/test_stt_provider_compatibility.py:131`. If the installed
   executable matches reviewed compatibility/version policy and smoke passes,
   no apt call is needed. If missing or incompatible, resolve/install a
   reviewed package version (or distribution-supported version range with
   recorded exact resolved package) from existing trusted Ubuntu repositories,
   with bounded acquire retries/timeouts and separate step budgets. Example
   policy to validate in shadow: apt update budget 120s, install budget
   180s, two bounded acquire attempts, then fail with exact phase; no
   unbounded retry or silent test skip. Verify version and smoke again.
   Do not restore shared dpkg databases, system libraries, or apt lists
   from an opaque mutable cache. A pinned .deb cache is optional later:
   key on runner family+arch+reviewed dependency lock/hash, require trusted
   signed repository metadata and exact package hashes, and install normally
   into the disposable runner. First measure whether this is worthwhile:
   normal apt+sysctl was only 13–20s in observed cases.
3. **Separate namespace/ffmpeg/archive prerequisites by test module.**
   `tests/test_whatsapp_bind_diagnostics.py:53,119` invokes
   `unshare -Urn`; probe that exact operation. If already available,
   skip the redundant sysctl; otherwise apply the existing narrowly scoped
   override only on the disposable runner for the namespace group and probe
   again. If unsupported, fail that required test job; never widen security
   settings, skip the case, or apply it on user servers. The full integrated
   suite still gets every prerequisite. Archive helper is required by
   `tests/test_agentcall_archive_push.py:83`; compile the fixture helper
   only for that dependency group and full suite, using the existing pinned
   Rust 1.95.0 minimal toolchain, locked Cargo manifest and
   `fixture-mountinfo` feature. Verify the toolchain before installing.
   Cache Cargo downloads/registry/git from keyed trusted cache; optionally
   cache compatible build intermediates by OS/arch/rustc+Cargo.lock+
   features/target. Build and validate the actual candidate source; never
   treat a reused binary/old head as current test proof. Keep fixture binary
   hash in the job receipt.
4. **Cache dependency downloads, not success.** Use existing pinned
   setup-python action's pip download-cache support keyed by Python+runner
   and approved dependency manifests/lock; still install/check each required
   extras group. Existing pyproject dependency ranges are not an immutable
   lock; migrate to an audited test dependency lock (including pytest-xdist)
   in a separate reviewed reproducibility change, not a silent resolver
   version change. For web, cache npm downloads keyed by lock+Node+runner
   and still execute `npm ci` and build. For native tools, cache compatible
   downloads first and key any compiled results by exact source/locked build
   inputs. Cold/missing/stale cache must fall back to verified setup or fail
   explicitly. Never require a new self-hosted runner or paid cache/storage
   product, increase spending limit, or restore secrets from cache.
5. **Eliminate duplicate workflow triggers only after coverage parity.**
   Preserve all currently required checks during shadow. Export exact
   invocation/fixture/environment/artifact manifests for the eight broad
   offline workflows; reconcile overlaps, then converge on one
   always-scheduled PR/merge-candidate aggregator and reusable module matrix.
   Prefer branch push only for protected main/integration and explicit
   non-PR use where needed; do not trigger duplicate branch-push and PR
   jobs for the same candidate. A push event can differ from a PR candidate
   merge tree: only dedupe proven identical exact tested SHA + setup +
   case/fixture inputs, not job label or source SHA alone. Keep mandatory
   full shared/auth/storage/schema, exact assembled release and scheduled
   full gates; current path-filtered proof cannot substitute missing checks.
   Change branch protection with the existing owner-approved process only
   after equivalent accepted required contexts exist.

### Benchmark and roll-forward gate

Measure on already scheduled ordinary PR/integration runs first; do not
create extra expensive full runs solely for benchmarking without approval.
Export job and step timestamps (GitHub metadata), candidate SHA, selected
module/group, runner image version, package/dependency lock hashes, cache
hit/miss, toolchain, exact fixture/collection count, retries, outcome.
Separate workflow-created-to-job-start queue time from setup and test run
time. Record cold and warm cache cohorts, successful vs failed/cancelled
separately; compare median/p95 only with adequate repeated samples.
For each change compare identical case/fixture scope and exact candidate
where feasible; report job count, runner minutes and critical-path elapsed
time, not just one unusually slow step. Re-run mandatory full unchanged
during selector shadow; compare selected vs full failure/coverage IDs.
Preflight/setup failure must produce a failed required check with useful
phase evidence, not false green. If performance improves but fixture coverage
or reproducibility regresses, revert that small setup change and keep full
checks. No workflow, budget, runner or deployment change is made by this note.

## Exact Git candidate evidence adapter (shadow-only follow-up)

Run locally with two full immutable commit IDs, not a branch label or a
caller-provided list of changed paths:

    python -m tools.select_git_tests --repo . --base <40-hex-base> --head <40-hex-tested-candidate> --event pull_request

The adapter executes read-only Git queries, requires the target base to be
an ancestor of the tested candidate (a divergent raw feature head goes to
full), parses NUL-separated name-status with both rename/copy paths, and
reads the manifest and tracked regular Python source/test blobs from both
exact trees. Its output carries exact base/head, diff/manifest and per-tree
Python source graph hashes, and both audit results. An unstaged working-tree
change is not evidence for the selected candidate. Missing refs, malformed
or non-UTF8 paths, untrusted/nonregular source evidence, timeout, unknown
manifest paths, changed manifest or missing referenced test files force
full. Additions/deletions/renames audit the corresponding old/new side
without inventing missing files. Changed non-Python source without graph
evidence remains full. The graph is still a lower-bound static Python audit;
Rust/Cargo/JS and runtime declarations need their own evidence before
activation.

Protected main push, merge queue, release, scheduled and explicit manual
runs deliberately demand full without selective gating. Unknown event
also demands full. This is a source-only adapter: it does not schedule
CI, run tests, perform a checkout/fetch, approve a merge or interpret
\`requires_full_suite\` as an actual test pass. Synthetic Git repository
tests exercise exact snapshots, dirty worktree independence, NUL paths,
rename/delete, missing base or divergent head, manifest changes, unknown
importers and protected events. The future required exact-head aggregator
still needs implementation and approval before wire-up.

### Shadow observation in the existing public-clone test job

The proposed step uses the existing full-depth checkout and standard Python
before dependency installation. On a PR, the event base and source head
must be the two exact parents of the checked-out event merge candidate
(`GITHUB_SHA`), not current branch tips. A direct source checkout, stale
or shallow history, an unrecognized event, mismatched parents, incomplete
mapping or a bounded 45-second tool timeout produces an advisory full
decision. Main and other integrated/protected events report full directly.
The step only writes JSON to its own job log, never job outputs. It adds no
checkout/fetch, dependencies, selected test runs or new job and leaves the
existing unconditional full pytest command and all other checks in place.
Rollback is removal of that one logging step; selector tests remain offline.

### CI-by-module item: duplicate trigger proof (2026-12-29)

PR 160 was merged into the implementation branch before these changes. A pure workflow test now requires every workflow that has both `pull_request` and `push` to restrict `push` to `main`. The three remaining unrestricted workflows (`agentcall-archive-push.yml`, `matrix-provider-bridge.yml`, and `telegram-rust-connector.yml`) now use `branches: [main]`; main keeps its push checks while a feature-branch commit is checked once through the PR event. Existing concurrency cancellation from PR 160 remains in place.

The selector was replayed against the last ten merged PRs (144, 146, 147, 148, 149, 150, 151, 153, 154 and 156) using each merge commit's first parent and exact merged tree. Every replay conservatively chose `full`, mostly due to unmapped paths, and some also hit shared/policy paths. This is not a completeness proof: the replay does not execute historical full suites, compare collected node IDs, or cover Rust/JS/native fixture dependencies and exact GitHub required-check contexts. Modular selection stays shadow-only until those gaps are measured and explained. No required checks were renamed or removed; branch protection would need an owner-approved change only after an equivalent aggregator/check context exists.
