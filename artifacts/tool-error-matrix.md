# UserIO HTTP tool-error matrix

Baseline: `bf3b7438`. Candidate: this change. Python 3.12, same fixtures and cases.

95 tools discovered through authenticated `tools/list`; 665 rows including non-applicable cases. Full answer texts: [Part 1](tool-error-matrix-1.md), [Part 2](tool-error-matrix-2.md).

| Case | HTTP calls | N/A | Marked before | Marked after |
|---|---:|---:|---:|---:|
| missing | 81 | 14 | 0 | 0 |
| wrong_type | 90 | 5 | 0 | 0 |
| unknown_extra | 95 | 0 | 11 | 11 |
| nonexistent_id | 77 | 18 | 77 | 28 |
| Telegram | 8 | 87 | 3 | 3 |
| тг | 8 | 87 | 3 | 3 |
| whats app | 8 | 87 | 3 | 3 |
| Total | 367 | 298 | 97 | 48 |

Marked = no usable correction, an internal detail, a scope refusal, or an absent ID not rejected.
N/A = the schema has no eligible field; no artificial field was added to force a call.
The benchmark uses loopback only, a disposable SQLite database, and no provider credentials.
Some tools are blocked by permissions, confirmation, or another input before checking the ID;
and some list/filter or idempotent operations keep their empty/no-change semantics. Those answers
remain marked rather than treated as evidence of actionable ID handling.

Reproduce with the same version of `scripts/run_error_matrix.py` and `scripts/run_read_bench.py`:

```sh
PYTHONPATH=/path/to/baseline/src python scripts/run_error_matrix.py > before.json
PYTHONPATH=src python scripts/run_error_matrix.py --before before.json --baseline bf3b7438 --reports artifacts > after.json
```
