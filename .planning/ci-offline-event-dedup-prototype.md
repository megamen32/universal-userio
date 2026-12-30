# Source-only offline CI trigger deduplication

Candidate base `00d35f5cb68f472bdb8f62cb2db92bfe6bd19f5c`.
This is a narrowly scoped follow-up to modular CI, not activation of the
selector, a release, or a change to branch protection.

## Evidence

Read-only GitHub Actions audit 2026-12-28 23:36–23:38 UTC, PR 135 head
`e607bfe0d304be198670b0e9ccea691d925e9b95`,
branch `chatgpt/fix-1709`. Every workflow below ran twice (push and
pull_request). Every run contained exactly one named `offline` job,
all successful at that source head.

| Workflow | Push run / job | PR run / job |
|---|---|---|
| Connector live history offline | 52405846632 / 162105466007 | 52405862669 / 162105518334 |
| Dion live history offline | 52405846552 / 162105465278 | 52405862630 / 162105518303 |
| History routing completion offline | 52405846730 / 162105466067 | 52405862720 / 162105518470 |
| Local history bindings offline | 52405846522 / 162105464932 | 52405862714 / 162105518676 |
| MAX offline connector | 52405846664 / 162105465583 | 52405862739 / 162105518198 |
| Mirror history binding offline | 52405846579 / 162105465592 | 52405862928 / 162105519236 |
| Relay history binding offline | 52405846592 / 162105465641 | 52405862709 / 162105518468 |
| VK live history offline | 52405846536 / 162105465344 | 52405862614 / 162105518316 |

The remote metadata proves duplicated trigger/job scheduling; it does not
prove that PR merge-tree checkout and plain branch checkout are identical.
Preserve the PR check (the relevant candidate), not reuse a push result.

GitHub API reported admin permission, default branch main, main
`protected=false`, explicit 404 "Branch not protected" for required status
checks, effective branch rules and repository/parent rulesets empty, no
protected branches. Repository search found no deploy/release scripts or
`workflow_run` consumers referencing these eight workflows; source confirms
only test jobs with no release/deployment/artifact job. An external merge
controller's unpublished rules are not established from this repository
inspection. Recheck any external gate and GitHub policies at delivery time;
do not modify auto-merge or protection to accommodate the change.

Reproduce read-only:

```sh
gh api repos/megamen32/universal-userio/branches/main
gh api repos/megamen32/universal-userio/branches/main/protection/required_status_checks
gh api repos/megamen32/universal-userio/rules/branches/main
gh api 'repos/megamen32/universal-userio/rulesets?includes_parents=true'
gh api 'repos/megamen32/universal-userio/actions/runs?head_sha=e607bfe0d304be198670b0e9ccea691d925e9b95&per_page=100'
gh api 'repos/megamen32/universal-userio/actions/runs/52405846632/jobs?per_page=100'
gh api 'repos/megamen32/universal-userio/actions/runs/52405862669/jobs?per_page=100'
```

## Exact source change

Only eight offline workflow event sections gain:

```yaml
on:
  push:
    branches: [main]
    tags: ['**']
    paths:
      # Existing workflow-specific path filters remain exactly unchanged.
  pull_request:
    paths:
      # Existing workflow-specific path filters remain exactly unchanged.
  workflow_dispatch:
```

Explicit tags wildcard retains the prior implicit tag-push eligibility;
tag push path filtering is not evaluated by the runner. Pull requests
retain all existing base branch eligibility and path filters, main push
retains the same path filters, and manual dispatch is explicitly optional
for deliberate pre-PR branch validation. Workflow names, job IDs/names,
action pins, permissions, commands, runtimes, and fixtures remain exactly
the same. No changes to public full Python/web/image builds, policy jobs,
native Rust/archive or release artifact workflows, scheduled/full-release
requirements, branch protection, or automated merge logic.

Expected behavior after approved delivery:
- Feature branch with a PR: a matching PR event runs each matching offline
  suite once; no extra automatic feature branch push job.
- Feature branch without PR: no automatic invocation of these eight
  offline suites on push. To validate intentionally, open a draft PR (same
  existing PR trigger), or manually dispatch the particular workflow on
  the branch after the manual trigger is available on the default branch.
  Untested code is not passed code; never publish a branch solely because
  its absent automatic check was not red.
- Main push: unchanged matching paths; tag push: preserved eligibility;
  unrelated path edits: unchanged filtered behavior for branch push/PR.
  Manual dispatch may intentionally run a suite without path matching.
- Existing green PR results mean the actual checked candidate only; do not
  accept a result from a different head/merge tree.

## Verification and rollback

`tests/test_ci_offline_event_dedup.py` tests candidate event configuration
and representative branch/PR/tag/manual/path rules. Its frozen baseline
fixture holds each exact original path list, workflow name and SHA-256 of
permissions+job body. This guarantees that this patch is event-only at
inspection time; a future intentional job edit must update that specific
fixture in review. The test is a narrow static model, not a general
emulation of GitHub scheduling. The actual YAML was also parsed locally
with the preinstalled YAML BaseLoader; no dependency added.

Before activation, recheck required contexts and external controllers'
expectations. For the first ordinary approved PR after delivery, verify
all applicable named offline jobs appear at the candidate SHA, with
identical case/fixture coverage. Verify ordinary main and tag behavior
using already scheduled events or a separately authorized test; no tag or
release is created for this proposal. A branch-only manual run is optional,
not automatic permission to spend. Roll back this event-only change if a
required check disappears, a branch/release gate expects a push job, or
PR/main/tag coverage differs. Reverting the single commit restores the
previous trigger configuration and removes the associated static fixture.

No workflow was pushed, dispatched or activated by this prototype.
