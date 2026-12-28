# Private legacy Voice caller acceptance (source-only fixture)

This is a non-production caller boundary exercise. It does not modify
`.github/workflows/voice-image.yml`, the GHCR private-package guard, caller
credentials, or any running release. The existing public workflow builds
`--target voice` by piping a tracked Git archive directly to Docker. The
current legacy target inherits the backend stage, whose Dockerfile COPY
requires the dispatcher, pinned Himalaya and both licenses, and the verified
Asterisk CLI library closure. The raw tracked archive is not the final
private context. Even if private package access is correct, this path is
incompatible with the explicit-input contract.

## Offline acceptance before wiring a replacement caller

From a disposable checkout of this reviewed revision, with no private
producer or provider configuration and no real artifact:

```sh
PYTHONPATH=scripts python3 -B -m unittest discover -s tests -p test_legacy_voice_caller_preflight_fixture.py
PYTHONPATH=scripts python3 -B -m unittest discover -s tests -p test_dispatcher_input.py
PYTHONPATH=scripts python3 -B -m unittest discover -s tests -p test_portable_voice_manifest.py
PYTHONPATH=scripts python3 -B -m unittest discover -s tests -p test_asterisk_archive_input.py
PYTHONPATH=scripts python3 -B -m unittest discover -s tests -p test_asterisk_console_fixture.py
```

The first suite uses inert tar members and an injected sentinel standing in
for the caller's build/push. It rejects a public Git archive, a private
artifact inside a public archive, a missing member, malformed member or
unverified receipt before that sentinel. It accepts a complete synthetic
private plan only to the inert sentinel. It is not a production check, an
image verification, or evidence that the actual old workflow rejects early.
Do not wire it directly to the release workflow or treat file presence as
digest or provenance verification. The existing input helpers establish the
real receipt and artifact checks.

## Exact private assembly contract (not commands to run in public CI)

After an independently authorized private caller exists, obtain the
dispatcher from its authorized producer with an independently supplied full
commit and SHA-256, not a local neighboring working tree. Verify the
Asterisk archive with the independently trusted keyring and reviewed lock as
described in [asterisk-cli-archive.md](asterisk-cli-archive.md). Use the
private caller's own protected, empty output directory. Set `USERIO_SHA`
to the full published main commit that contains the reviewed changes;
the draft PR head is not a deployable main revision. Then use only the
documented mode corresponding to the intended Dockerfile target.

Legacy `voice` preserves backend/dispatcher ABI; it does not accept a
portable adapter:

```sh
python3 scripts/container_release.py context --private-dispatcher-context \
  --revision "$USERIO_SHA" --output "$PRIVATE_CONTEXT" \
  --dispatcher-artifact "$PRIVATE_DISPATCHER_FILE" \
  --dispatcher-revision "$PUBLISHED_DISPATCHER_COMMIT" \
  --dispatcher-sha256 "$EXPECTED_DISPATCHER_SHA256" \
  --asterisk-receipt "$ASTERISK_INPUT/asterisk-input.json" \
  --asterisk-root "$ASTERISK_INPUT/deploy/containers/external"
```

This calls the existing dispatcher verification and Asterisk closure
verification, uses pinned Himalaya plus licenses, and generates a new 0600
context and source identity. Keep both context and resulting image private.
Only after validating the exact context receipt, expected tar members and
artifact digests may an independently approved private caller consume
that exact context for `--target voice` in its existing release process.
Its package visibility and authorization preflight must remain independently
enforced; do not broaden access or push from a public runner.

Portable `portable-voice` is separate and does not accept a dispatcher:

```sh
python3 scripts/container_release.py context --portable-voice \
  --revision "$USERIO_SHA" --output "$PORTABLE_PRIVATE_CONTEXT" \
  --adapter-artifact "$PRIVATE_ADAPTER_FILE" \
  --asterisk-receipt "$ASTERISK_INPUT/asterisk-input.json" \
  --asterisk-root "$ASTERISK_INPUT/deploy/containers/external"
```

The adapter must match the published pin in `scripts/voice_container.py`.
This generates the private portable release manifest. The same Asterisk
closure must satisfy both paths. Do not mix the CLI modes or infer that
`portable-voice-core` is a full voice service. A combined deployment must
explicitly choose the legacy or portable ABI per component; that work needs
a separate caller integration and acceptance. No private producer input
belongs in a public prerelease, workflow artifact, or public core.

Further acceptance is held until the private caller provenance, full
runtime ABI/loader and security/license reviews, and owner-approved
synthetic runtime acceptance exist. The fixture proves none of those.
