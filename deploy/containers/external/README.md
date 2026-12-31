# Site add-ons

The public dispatcher source and its sibling package live under
`scripts/userio_hermes_dispatcher.py` and `scripts/userio_hermes_dispatcher_lib/`.
The release context copies these exact pinned public Git objects into this
layout; the backend image also copies the public sources directly. The
standalone entry remains at `/opt/userio-migration-deps/userio_hermes_dispatcher.py`.
No external private repository is required by the public build. Runtime
credentials and optional installation-specific configuration remain outside
Git and build inputs.

An optional installation-specific Secretary voice adapter may be provided by
its operator at runtime; it is not part of the public dispatcher package.
UserIO loads it only when its explicit voice configuration is set.
