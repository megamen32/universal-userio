#!/bin/sh
# Run against a backend image built from a release context extracted with umask 077.
set -eu
image=${1:?usage: backend_image_permissions.sh IMAGE}
docker run --rm -i --pull=never --network none --read-only --user 1000:1000 \
    --entrypoint /bin/sh "$image" -eu <<'CHECK'
test "$(id -u)" = 1000
python -c 'import universal_userio.container_runtime'
python -c 'import runpy; runpy.run_path("/opt/userio-matrix-bridge/bridge.py")'
test -r /opt/universal-userio/pyproject.toml
test -r /opt/universal-userio/.userio-release.json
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
