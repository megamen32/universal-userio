#!/bin/sh
# Start an image that was built from a public clone and check that it works.
# Uses no account, no network of the host and no file outside the image.
set -eu
target=${1:?usage: public_image_smoke.sh TARGET IMAGE}
image=${2:?missing image}
name=userio-smoke-$$
trap 'docker rm -f "$name" >/dev/null 2>&1 || true' EXIT

run() { docker run --rm --network none --entrypoint /bin/sh "$image" -euc "$1"; }

serves_api() {
    docker run -d --name "$name" --network none \
        -e USERIO_API_TOKEN="$(od -An -N16 -tx1 /dev/urandom | tr -d ' \n')" \
        -e USERIO_DB_PATH=/tmp/userio.sqlite3 -e USERIO_AI_ENDPOINT=http://127.0.0.1:9/v1 \
        -e USERIO_AI_MODEL=none -e USERIO_AI_TOKEN=none \
        "$image" python -m universal_userio.runtime >/dev/null
    for _ in $(seq 30); do
        if docker exec -i "$name" python - 2>/dev/null <<'PYTHON'
import os
import urllib.request

request = urllib.request.Request("http://127.0.0.1:18093/v1/accounts")
request.add_header("Authorization", " ".join(["Bearer", os.environ["USERIO_API_TOKEN"]]))
assert urllib.request.urlopen(request, timeout=2).status == 200
PYTHON
        then
            echo "UserIO answers"
            return 0
        fi
        sleep 1
    done
    docker logs "$name"
    return 1
}

case "$target" in
backend | voice)
    run '/usr/sbin/asterisk -V; /opt/userio-migration-deps/himalaya --version; test -x /usr/local/bin/userio-telegram-grammers; test -x /opt/userio-ocr/userio-ocr; test -x /opt/userio-dion-call-helper'
    # Import the exact standalone entry in its deployed layout, without running
    # main or using any runtime configuration/network.
    run 'test -x /opt/userio-migration-deps/userio_hermes_dispatcher.py; python -I -B -c "import importlib.util, sys; spec = importlib.util.spec_from_file_location(\"public_dispatcher_smoke\", \"/opt/userio-migration-deps/userio_hermes_dispatcher.py\"); module = importlib.util.module_from_spec(spec); sys.modules[spec.name] = module; spec.loader.exec_module(module); assert callable(module.main)"'
    # Launch the packaged stdio facade without a provider, session or secret.
    run 'echo "{\"connectors\":[]}" >/tmp/facade-smoke.json
         echo "{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"initialize\",\"params\":{}}" |
             userio-mcp-facade --config /tmp/facade-smoke.json |
             python -c "import json, sys; assert json.load(sys.stdin)[\"result\"][\"serverInfo\"][\"name\"] == \"userio-mcp-facade\""'
    serves_api
    ;;
portable-voice)
    run '/usr/sbin/asterisk -V; python /opt/universal-userio/scripts/voice_container.py payload'
    ;;
frontend)
    run 'nginx -t; test -s /usr/share/nginx/html/index.html'
    ;;
*)
    echo "unknown target: $target" >&2
    exit 2
    ;;
esac
