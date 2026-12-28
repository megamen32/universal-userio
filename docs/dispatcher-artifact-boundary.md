# Private Hermes dispatcher boundary

The legacy backend secretary worker uses `/opt/userio-migration-deps/userio_hermes_dispatcher.py`.
Its producer is the private repository `megamen32/hermes-unified-inbox`,
source `scripts/userio_hermes_dispatcher.py`. Do not fetch it from the public
UserIO CI workflow, bundle it in a public release, or copy it implicitly from a
server checkout. A public source build and the Voice supervisor (whose workers
exclude the secretary dispatcher) must not depend on it. The legacy `voice`
Docker target currently inherits the backend base; the Dockerfile and workflow
must be updated in coordination before adopting a public-core context.

## Explicit build-context modes

A public core context contains no dispatcher input:

```bash
python3 scripts/container_release.py context --public-core --revision "$USERIO_SHA" --output "$PUBLIC_CONTEXT"
```

This replaces the implicit mode for public contexts, including the temporary
`build-context-$sha` release consumed by `.github/workflows/backend-image-artifact.yml`.
A public context and image must never contain a private dispatcher. The
existing public workflow's unconditional dispatcher COPY needs separate
integration; changing the context alone is not a deployable complete fix.

An authorized private-only legacy build can preserve the previous image/worker
interface using an immutable local artifact produced by its owner:

```bash
python3 scripts/container_release.py context --private-dispatcher-context \
  --revision "$USERIO_SHA" --output "$PRIVATE_CONTEXT" \
  --dispatcher-artifact "$PRIVATE_DISPATCHER_FILE" \
  --dispatcher-revision "$PUBLISHED_DISPATCHER_COMMIT" \
  --dispatcher-sha256 "$EXPECTED_DISPATCHER_SHA256" \
  --asterisk-receipt "$ASTERISK_INPUT/asterisk-input.json" \
  --asterisk-root "$ASTERISK_INPUT/deploy/containers/external"
```

The commit and SHA-256 are independently supplied from the trusted private
producer, never derived from an arbitrary input file during release. Asterisk
requires the independently verified archive input from asterisk-cli-archive.md;
there is no builder-host fallback. No
network or checkout access is performed by the dispatcher helper. The
artifact, this context, and its resulting image stay private. Never upload
this context to a public prerelease. This is a private build compatibility
path only.

For a public-core image with an owner-configured secretary, provision the exact
private artifact separately at the documented runtime path and mount it
read-only. Before activating that worker, check the exact independently pinned
commit and hash:

```bash
python3 scripts/dispatcher_input.py --artifact "$PRIVATE_DISPATCHER_FILE" \
  --revision "$PUBLISHED_DISPATCHER_COMMIT" --sha256 "$EXPECTED_DISPATCHER_SHA256"
```

Only source identity metadata is printed. The runtime/service operator must
ensure the same bytes are mounted, r/o, before enabling the secretary. Do not
drop an existing configured secretary or start without its verified artifact.
A public core or voice deployment that does not configure that worker does not
require the dispatcher. Production worker configs are not changed by this
source patch.

The existing `--portable-voice` context path does not accept dispatcher input,
and remains separate from the inherited legacy `voice` target. An implicit
unqualified legacy `context` invocation now stops with an explicit mode
diagnostic instead of copying private source. Coordinate private callers and
public Docker/workflow integration before release; do not merge this isolated
source patch as a standalone production change.
