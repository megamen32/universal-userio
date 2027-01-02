# Private Rust startup selection and remaining trust boundary

The current process source is established by the existing Python runtime,
not by the request. This document describes repository source evidence only;
no live deployment file, environment value, database or credentials were read.

## Established non-secret selection

- `src/universal_userio/runtime.py` main takes `os.environ`, requires and
  strips `USERIO_DB_PATH` before warmup, and build_service constructs its
  store using that same selected environment key. The optional release path
  uses absent-only defaulting. Neither selection certifies authority.
- `deploy/universal-userio.service` uses a systemd environment file and
  a service working directory; `scripts/container_release.py` prepare
  captures the existing running process configuration into a private
  deployment JSON. `container_runtime.py` launches the selected worker
  with that environment and working directory. The checked-in example is
  not evidence of an actual installed path or user.
- The private Rust process startup module selects only these two exact
  non-secret environment keys. It does not enumerate environment values,
  inspect deployment configuration files or open a database. The selected
  path remains distinct from trusted path/connection provenance.
- Listener address and port in Python are separate startup settings. The
  configured bind address is not proof of a public route origin. The
  Rust process selector intentionally does not generate an origin from it.

## Missing evidence, not something a request can assert

1. **Deployment path / connection.** A real startup adapter must bind the
   actual deployed process identity, selected path and current working
   directory/mount context to the same opened read-only SQLite connection.
   The current `ReadStore::open_read_only(path)` and
   `open_read_dependencies` reject some malformed files but do not prove
   the trusted path ancestors or prevent all path substitution. The
   deployment should supply a reviewed, non-secret path identity contract;
   verify opened identity against it and conservatively reject missing or
   inconsistent evidence. Do not copy private environment or owner seed
   values to a config fixture.
2. **Actual owner.** The legacy `SQLiteUserIOStore.owner()` selects the
   current owner from settings joined to users. The service seed and
   current principal/capability checks are distinct from choosing a path.
   Use actual verified store observations on the same connection and keep
   route restrictions and capability checks mandatory. Never derive an
   admitted owner from an id/role supplied by a request or a sample config.
3. **Actual route origin.** Legacy `_base_url` evaluates request Host and
   forwarding headers. The checked-in frontend forwards the header, and
   installation instructions require the external proxy to overwrite
   trust headers. The external proxy's deployed overwrite/origin evidence
   is not in this Git tree. A future adapter must bind the verified transport
   origin to deployment-selected public origin and the existing per-route
   proxy eligibility, not blindly trust caller headers or infer it from
   loopback binding. Missing evidence is unavailable, not a default grant.

The new process selection is uncalled; readiness remains Unverified.
No listener/auth activation, permission change, real database or credential
access, owner seeding, provider calls, or production deployment.


## Private proof-gated composition

The uncalled Unix composition now consumes an opaque same-selection startup
path witness, rechecks the verified absolute path resolution and each ancestor
and file identity before the existing read-only SQLite open, and checks the
opened connection's reported main path and path identities again. Relative
configuration requires independently verified working-directory context.
Missing or mismatched database provenance refuses before open. Unverified
optional release metadata is not opened and is not required for the core.

No production producer for that witness is present: the existing synthetic
tests alone build it from test-owned files. The check is not independent
open-descriptor inode verification or protection against a malicious authorized
directory writer. The actual deployment custody proof remains mandatory.
The reviewed core schema inspector now runs in this composition on the
same newly opened read-only connection after enabling and checking its
connection-local query_only restriction. It reads only fixed metadata for
the eleven already implemented core-read tables, within a read snapshot,
and rechecks the witnessed DB path afterward. A complete schema report
removes only the store/schema prerequisite from the startup diagnostic;
missing, incompatible or unavailable metadata keeps it missing.
Admission and same-store effects remain independently unverified even
if the schema is complete. Readiness is always Unverified. No owner,
route, readiness or authority is constructed.

The selected-path low-level opener accepts only the private custody-checked configuration/path witness minted by the uncalled trusted composition after identity revalidation. The original raw-path entry is compiled only for disposable tests. No sibling runtime module can substitute an unrelated database or release path through that opener. This still does not establish a production custody issuer, owner trust or readiness.

The private validated selected-path open additionally requires SQLite 3.31 or
later and its standard Unix VFS with `SQLITE_OPEN_READONLY | SQLITE_OPEN_NOFOLLOW`.
The flag adds SQLite's final-filename symlink refusal at open, independently
of the earlier pathname checks. It is not a guarantee of ancestor symlink
refusal or atomic pathname resolution across SQLite versions. An
unavailable version, VFS or open refuses without retrying a weaker open. The
low-level legacy/test path is unchanged. This check is defense in depth, not
an opened descriptor device/inode or mount custody proof; readiness and the
other independently verified prerequisites remain unchanged.


## Native writer deployment is a separate operator cutover

The current Docker Compose backend and voice both mount the same writable
UserIO state. The existing `replace-backend` release retains the old
Config, HostConfig, mounts and other containers, so its successful receipt
cannot establish an exclusive native writer or select the standalone
native UID/GID 65532. The historical systemd-to-container `cutover` backup
is not an attested snapshot of this current shared deployment.

The existing release CLI now has a planning-only action:

```text
container_release.py native-writer-cutover-plan --dry-run --revision <full-sha> --expected-container <full-backend-id> --receipt-directory <protected-receipt>
```

It reads the protected historical baseline, requires the exact backend and
voice identities and one shared writable bind mount, and produces only a
dry-run plan. The baseline is not a fresh observation. The simulation tests
cannot authorize a real operation. The restore-drill helper can exclusively
copy and fsync an already selected closed backup into a distinct private
directory, run SQLite quick checks and compare exact bytes; that receipt
does not by itself prove a consistent snapshot of the original database
or independence of the backup storage.

The TODO for the real release operator is to bind a fresh owner-authorized
maintenance lease and all-writer inventory, drain and stop every old writer
including voice, publish the independently durable consistent backup and
restore proof for that exact drain, and stage a separate UID/GID 65532
private directory (0700) and single-link DB file (0600) without touching
the original. The actual native image and installed binary manifest must
match the reviewed revision. The same-open native writer must verify the
owner, WAL and complete schema migration; operation admission and full
native acceptance are separate required receipts before switching ingress.

A failure before candidate start requires exact role-state and original-DB
readback before restoring old roles. Any attempted candidate start may have
unknown effects: preserve both the original and candidate snapshots and
reconcile before an operator-approved rollback. Never silently restart old
writers or overwrite the original with unknown new writes. Until this real
operator publisher and complete runtime acceptance exist, native activation
remains unavailable and the existing ordinary legacy release is unchanged.
