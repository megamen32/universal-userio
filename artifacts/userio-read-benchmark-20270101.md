# Native HTTP read benchmark, 2027-01-01

Measured application revisions: baseline `631dcc172ae9e92d4352d729d1f42948d7a919ff`; candidate `122f06a35e354c8a049f28a50e09c9ea54ef6ae5`. Python 3.12.16, SQLite 3.55.0, Rust/Cargo 1.95 optimized native PyO3 module, identical Rust source in both revisions. Compiled module SHA256 `21aa5779a2ece54f6a1e9659ed9ec9e12c09ec8d72027b77c9385c0204bd492d`; actual selected evaluator was the imported native function. All measurements used separate copies of one synthetic fixture, no real data, real provider requests, call admission, or deployment. The benchmark process allowed only its owned HTTP loopback socket.

Fixture: 2,000 ordinary conversations plus one diagnostic, 225,000 messages in seven sources (largest conversation 40,000), 20,000 searchable attachment texts, 225,000 durable events, 2,000 claim logs, one proposed action, one synthetic profile share/audit and three terminal local call receipts. Unread marks and contacts were seeded by the fixture builder. The marked fixture refuses arbitrary DB paths.

Actual authenticated HTTP `tools/list` returned 95 descriptors, 27 `readOnlyHint=true`. One explicitly excluded provider-backed meeting read: `userio.meetings.telemost.get`; the other 68 were not declared read-only. `accounts.add` was measured as local URL generation only (URL not opened). All 26 remaining tools passed all 12 calls each, 312/312 successful before and after. Separate capture processes for the two exact revisions returned 30/30 identical complete normalized replies in the same row order. No successful case had median >0.3 seconds on this computer.

## Original recorded HTTP medians (seconds; 3 calls per case)

**Evidence qualification (review follow-up):** The original reproduction copied a database initialized with the candidate schema, without explicitly dropping the candidate index on baseline copies. Therefore the historical table is not certified evidence of an index-isolated baseline. The previous reply comparer also recursively decoded message text as JSON and could discard user data named `age_seconds` or `reused`. The 30/30 figure is the output of that previous comparer, not proof of equality under the corrected comparator. Raw receipt hashes and measured values below are preserved unchanged for audit; neither the full HTTP benchmark nor the prior captures have been rerun/re-certified under the corrected procedure in this follow-up.


| tool | baseline normal | old | largest | deep | candidate normal | old | largest | deep |
|---|---:|---:|---:|---:|---:|---:|---:|---:|
| fetch | 0.0292 | 0.0279 | 0.0289 | 0.0282 | 0.0367 | 0.0312 | 0.0328 | 0.0321 |
| search | 0.2800 | 0.2669 | 0.2782 | 0.2729 | 0.2785 | 0.2757 | 0.2687 | 0.2811 |
| userio.accounts.add | 0.0010 | 0.0009 | 0.0009 | 0.0012 | 0.0010 | 0.0009 | 0.0009 | 0.0009 |
| userio.accounts.list | 0.0010 | 0.0009 | 0.0010 | 0.0009 | 0.0008 | 0.0008 | 0.0007 | 0.0009 |
| userio.calls.dion.get | 0.0014 | 0.0010 | 0.0013 | 0.0011 | 0.0010 | 0.0009 | 0.0009 | 0.0009 |
| userio.calls.matrix.get | 0.0009 | 0.0009 | 0.0009 | 0.0009 | 0.0009 | 0.0009 | 0.0008 | 0.0009 |
| userio.calls.telegram.get | 0.0008 | 0.0009 | 0.0011 | 0.0012 | 0.0009 | 0.0009 | 0.0009 | 0.0009 |
| userio.channels.list | 0.0251 | 0.2271 | 0.0207 | 0.1623 | 0.0226 | 0.2350 | 0.0290 | 0.1748 |
| userio.channels.read | 0.0040 | 0.0078 | 0.0076 | 0.0074 | 0.0044 | 0.0090 | 0.0083 | 0.0077 |
| userio.channels.search | 0.1189 | 0.1516 | 0.1460 | 0.1590 | 0.1294 | 0.1536 | 0.1687 | 0.1690 |
| userio.conversation.get | 0.0041 | 0.0075 | 0.0077 | 0.0079 | 0.0058 | 0.0074 | 0.0085 | 0.0079 |
| userio.diagnostic.get | 0.0011 | 0.0011 | 0.0010 | 0.0009 | 0.0010 | 0.0009 | 0.0010 | 0.0009 |
| userio.inbox.list_new | 0.0876 | 0.0851 | 0.0874 | 0.0880 | 0.0870 | 0.0829 | 0.0836 | 0.0870 |
| userio.messenger.capabilities | 0.0011 | 0.0010 | 0.0010 | 0.0011 | 0.0012 | 0.0011 | 0.0010 | 0.0009 |
| userio.messenger.events | 0.0817 | 0.0764 | 0.0835 | 0.0806 | 0.0843 | 0.0797 | 0.0839 | 0.0797 |
| userio.messenger.get | 0.0013 | 0.0009 | 0.0010 | 0.0010 | 0.0010 | 0.0010 | 0.0010 | 0.0011 |
| userio.messenger.question.audit | 0.0016 | 0.0024 | 0.0022 | 0.0025 | 0.0019 | 0.0023 | 0.0023 | 0.0022 |
| userio.profile_share.audit | 0.0008 | 0.0008 | 0.0009 | 0.0009 | 0.0009 | 0.0007 | 0.0008 | 0.0009 |
| userio.profile_share.list | 0.0010 | 0.0009 | 0.0009 | 0.0008 | 0.0009 | 0.0008 | 0.0009 | 0.0008 |
| userio.workspace.claim_log | 0.0010 | 0.0009 | 0.0008 | 0.0009 | 0.0009 | 0.0008 | 0.0008 | 0.0008 |
| userio.workspace.exclusions.list | 0.0009 | 0.0008 | 0.0008 | 0.0008 | 0.0008 | 0.0009 | 0.0011 | 0.0008 |
| userio.workspace.policy.chats.list | 0.0058 | 0.0112 | 0.0055 | 0.0014 | 0.0056 | 0.0055 | 0.0055 | 0.0014 |
| userio.workspace.policy.evaluate | 0.0009 | 0.0009 | 0.0009 | 0.0008 | 0.0009 | 0.0008 | 0.0011 | 0.0009 |
| userio.workspace.policy.get | 0.0007 | 0.0008 | 0.0007 | 0.0008 | 0.0008 | 0.0008 | 0.0008 | 0.0010 |
| userio.workspace.poll | 0.0031 | 0.0030 | 0.0030 | 0.0029 | 0.0030 | 0.0030 | 0.0029 | 0.0028 |
| userio.workspace.triage.get | 0.0010 | 0.0008 | 0.0008 | 0.0008 | 0.0009 | 0.0009 | 0.0009 | 0.0009 |

## SQL plans and migration cost

The first candidate `d86e678c` regressed ordinary list latency (~0.0244→0.0536s) and added two unused indexes. Both changes were removed, retaining only the measured coverage index. The following is the historical plan/cost report; it was not remeasured in this correction. The prior freshness diagnostic was source-only, not the actual account-scoped join. The corrected script now reports the working `latest_message_at` query with its account filter, so the old freshness plan is not evidence for that join. Latest-message lookup already uses `messages_conversation_idx`; document-row lookup already uses covering `sqlite_autoindex_search_documents_1`; the original fresh-account MAX seek uses covering `messages_source_freshness_idx (user_id=? AND source=?)`. Coverage before scanned the index range via `messages_unread_conversation_idx (user_id=?)` and read each body. Coverage after uses covering `messages_text_coverage_idx (user_id=?)`. Three direct query samples gave median 0.060219→0.005794s, same count 225000 (10.4× faster). Actual retained index creation **0.153042s** on another exact fixture copy; old redundant index creation took 0.219097 and 0.057304s on the preceding equal-size synthetic fixture. The three top successful HTTP tools were already under the requested 0.3s threshold on this isolated machine. No claim is made of a threefold HTTP speedup or a live deployment.

## Reproduction

Use Python 3.12+ with the pinned FastAgent 0.10.43 and project regex/cryptography dependencies; compile the exact native extension under Rust 1.95 release. Keep baseline and candidate source checkouts separate; both must use the same isolated native module directory and synthetic fixture copies. Example (paths illustrative):

```sh
export PYTHONDONTWRITEBYTECODE=1 USERIO_CORE_READ_VALIDATION=python
PYTHONPATH=candidate/src python candidate/scripts/bench_tool_store.py fixture.sqlite
cp fixture.sqlite before.sqlite; cp fixture.sqlite after.sqlite
cp fixture.sqlite before-capture.sqlite; cp fixture.sqlite after-capture.sqlite
# The fixture builder initializes the candidate schema. Never let its new index
# leak into either baseline copy. This command refuses unmarked databases.
PYTHONPATH=candidate/src python candidate/scripts/read_bench_fixture.py prepare-baseline before.sqlite before-capture.sqlite
export USERIO_CORE_READ_VALIDATION=rust NO_PROXY=127.0.0.1,localhost
PYTHONPATH=baseline/src:native python candidate/scripts/run_read_bench_isolated.py bench before.sqlite > before.json
PYTHONPATH=candidate/src:native python candidate/scripts/run_read_bench_isolated.py bench after.sqlite > after.json
PYTHONPATH=baseline/src:native python candidate/scripts/run_read_bench_isolated.py capture capture before-capture.sqlite before-capture.json
PYTHONPATH=candidate/src:native python candidate/scripts/run_read_bench_isolated.py capture capture after-capture.sqlite after-capture.json
PYTHONPATH=candidate/src:native python candidate/scripts/compare_read_results.py compare before-capture.json after-capture.json
python candidate/scripts/explain_read_repairs.py before.sqlite
python candidate/scripts/explain_read_repairs.py after.sqlite
```

Raw synthetic receipt hashes (SHA256):
- baseline-final.json: `559bd8e1e9018fd602bc915b3d3f272c6b1b8b84d4c32f275ed4eb9b2142e7a2`
- followup-final.json: `9b882a23ff79d502f4bda0b09fda3df23a7045158f23ac9a4feb4215db2ce61e`
- baseline-final-capture.json: `717e062f137dbe4b33e1e33c89e289a11848657c1fb698d5c7551245c9e367d0`
- followup-final-capture.json: `835b22fbcc21cb6ac2e9ca7b0479ea52751d07e3d7953cb9ef89b36cd798911d`
- fixture-final.sqlite: `57e271478e4633c11107b9efcdc9174b4fd8486614978e142ca85c6f7196ea60`
- index-final.log: `ad533821534d5606189f055498aa4fb5abaaf1374989b3732345945323eae372`

No fleet benchmark was launched. No pending CI was superseded by a remote push.
