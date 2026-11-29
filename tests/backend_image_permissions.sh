#!/bin/sh
# Run against a backend image built from a release context extracted with umask 077.
set -eu
image=${1:?usage: backend_image_permissions.sh IMAGE CONTEXT REVISION}
manifest=${2:?missing release context}/deploy/containers/release.json
revision=${3:?missing expected commit}
expected=$(python3 - "$manifest" "$revision" <<'PYTHON'
import hashlib
import json
import re
import sys
from pathlib import Path

raw = Path(sys.argv[1]).read_bytes()
identity = json.loads(raw)
if not re.fullmatch(r"[0-9a-f]{40}", sys.argv[2]) or identity["commit"] != sys.argv[2]:
    sys.exit("release context does not identify the expected commit")
if not re.fullmatch(r"[0-9a-f]{64}", identity["manifest_sha256"]):
    sys.exit("invalid manifest digest in the release context")
print(hashlib.sha256(raw).hexdigest())
PYTHON
)
docker run --rm -i --pull=never --network none --read-only --user 1000:1000 \
    --entrypoint /bin/sh "$image" -seu -- "$expected" <<'CHECK'
test "$(id -u)" = 1000
python -c 'import universal_userio.container_runtime'
python -c 'import runpy; runpy.run_path("/opt/userio-matrix-bridge/bridge.py")'
test -r /opt/universal-userio/pyproject.toml
printf '%s  %s\n' "$1" /opt/universal-userio/.userio-release.json | sha256sum -c -
test -r /opt/userio-migration-deps/userio_hermes_dispatcher.py
test ! -x /opt/userio-migration-deps/userio_hermes_dispatcher.py
test -x /usr/local/bin/universal-userio-gmail-password
test -x /opt/userio-ocr/userio-ocr
test -x /opt/userio-dion-call-helper
/usr/sbin/asterisk -V
/opt/userio-migration-deps/himalaya --version
cd /opt/userio-telegram-qr
node --check server.mjs
node -e 'require("telegram"); require("qrcode")'
cd /opt/userio-whatsapp-qr
node --check server.mjs
node --input-type=module -e 'await import("@whiskeysockets/baileys")'
CHECK
