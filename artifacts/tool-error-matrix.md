# UserIO HTTP tool-error matrix

Baseline: `3efaafb5`. Candidate: this change. Python 3.12, same fixtures and cases.

96 tools discovered through authenticated `tools/list`; 672 rows including non-applicable cases. Full answer texts: [Part 1](tool-error-matrix-1.md), [Part 2](tool-error-matrix-2.md).

| Case | HTTP calls | N/A | Marked before | Marked after |
|---|---:|---:|---:|---:|
| missing | 81 | 15 | 0 | 0 |
| wrong_type | 90 | 6 | 0 | 0 |
| unknown_extra | 96 | 0 | 4 | 3 |
| nonexistent_id | 77 | 19 | 28 | 14 |
| Telegram | 8 | 88 | 3 | 3 |
| тг | 8 | 88 | 3 | 3 |
| whats app | 8 | 88 | 3 | 3 |
| Total | 368 | 304 | 41 | 26 |

Marked = no usable correction, an internal detail, a scope refusal, or an absent ID not rejected.
N/A = the schema has no eligible field; no artificial field was added to force a call.
The benchmark uses loopback only, a disposable SQLite database, and no provider credentials.
The audit reads the whole answer: an error may name another field than the case's, and a
warning may carry the allowed fields.
Some tools are blocked by permissions before checking the ID, and some list/filter or
idempotent operations keep their empty/no-change semantics. Those answers remain marked
rather than treated as evidence of actionable ID handling.

Reproduce with the same version of `scripts/run_error_matrix.py` and `scripts/run_read_bench.py`:

```sh
PYTHONPATH=/path/to/baseline/src python scripts/run_error_matrix.py > before.json
PYTHONPATH=src python scripts/run_error_matrix.py --before before.json --baseline 3efaafb5 --reports artifacts > after.json
```
