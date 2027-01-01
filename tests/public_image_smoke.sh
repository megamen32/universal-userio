#!/bin/sh
# Start an image that was built from a public clone and check that it works.
# Uses no real account or host network; a temporary synthetic fixture is the only bind mount.
set -eu
target=${1:?usage: public_image_smoke.sh TARGET IMAGE}
image=${2:?missing image}
name=userio-smoke-$$
fixture_dir=''
trap 'docker rm -f "$name" >/dev/null 2>&1 || true; if [ -n "$fixture_dir" ]; then rm -rf "$fixture_dir"; fi' EXIT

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

# Test the native image's actual entrypoint as PID 1; the host-side Python
# parser is only a fixture controller and is not included in the image.
native_request() {
    status=$1 path=$2 expected=$3 authorization=${4:-}
    response=$(timeout 5 docker exec "$name" /bin/bash -euc '
        exec 3<>/dev/tcp/127.0.0.1/"$1"
        printf "GET %s HTTP/1.1\r\nHost: 127.0.0.1:%s\r\nConnection: close\r\n" "$2" "$1" >&3
        if [ -n "$3" ]; then printf "Authorization: %s\r\n" "$3" >&3; fi
        printf "\r\n" >&3
        cat <&3
    ' _ "$port" "$path" "$authorization")
    printf '%s\n' "$response" | python3 -c '
import http.client, io, json, sys
class FixtureSocket:
    def makefile(self, *args, **kwargs):
        return io.BytesIO(sys.stdin.buffer.read())
response = http.client.HTTPResponse(FixtureSocket()); response.begin()
assert response.status == int(sys.argv[1]), response.status
assert response.getheader("Content-Type") == "application/json"
assert response.getheader("Cache-Control") == "no-store"
assert response.getheader("Access-Control-Allow-Origin") is None
assert json.loads(response.read(16385)) == json.loads(sys.argv[2])
' "$status" "$expected"
}

serves_native_bootstrap() {
    status=0
    docker run --rm --network none "$image" >/dev/null 2>&1 || status=$?
    test "$status" -eq 2  # configured default refuses missing DB/auth
    docker run -d --name "$name" --network none --read-only --cap-drop ALL \
        --security-opt no-new-privileges "$image" --port 0 >/dev/null
    port=''
    for _ in $(seq 30); do
        port=$(docker logs "$name" 2>/dev/null | sed -n 's/^USERIO_NATIVE_LISTEN=127\.0\.0\.1:\([0-9][0-9]*\)$/\1/p')
        if [ -n "$port" ]; then break; fi
        sleep 1
    done
    test -n "$port"
    docker exec "$name" /bin/sh -euc '
        test "$(readlink /proc/1/exe)" = /usr/local/bin/userio-native-server
        test "$(id -u)" = 65532
        test -x /usr/local/bin/userio-telegram-grammers
        if command -v python || command -v python3; then exit 1; fi
        sha256sum -c /opt/universal-userio/native-core-source/native-server.sha256
        sha256sum -c /opt/universal-userio/native-core-source/native-server-sources.sha256
        grep -Fq " /usr/local/bin/userio-telegram-grammers" /opt/universal-userio/native-core-source/native-server.sha256
        grep -Fq " /opt/userio-telegram-grammers/Cargo.toml" /opt/universal-userio/native-core-source/native-server-sources.sha256
        grep -Fq " /opt/userio-telegram-grammers/src/main.rs" /opt/universal-userio/native-core-source/native-server-sources.sha256
        grep -Fq " /opt/universal-userio/native-core-source/rust/userio-core/Cargo.toml" /opt/universal-userio/native-core-source/native-server-sources.sha256
        grep -Fq " /opt/universal-userio/native-core-source/rust/userio-core/src/lib.rs" /opt/universal-userio/native-core-source/native-server-sources.sha256
    '
    native_request 200 /healthz '{"status":"ok","service":"userio-native-server"}'
    native_request 503 /readyz '{"status":"unavailable","error":"dependencies_unavailable"}'
    native_request 404 /v1/accounts '{"error":"route_not_available"}'
    docker stop --time 5 "$name" >/dev/null
    test "$(docker inspect --format '{{.State.ExitCode}}' "$name")" -eq 0
}

# Test the real selected native image command with only fictional, read-only
# fixture custody. Host Python generates test data and parses replies; the
# image stays Python-free and no ports or host network are published.
native_configured_primary_read() {
    payload='{"jsonrpc":"2.0","id":9,"method":"tools/call","params":{"name":"userio.workspace.triage.get","arguments":{"user_id":"fictional-other-owner"}}}'
    response=$(timeout 5 docker exec "$name" /bin/bash -euc '
        exec 3<>/dev/tcp/127.0.0.1/"$1"
        export LC_ALL=C
        printf "POST /mcp HTTP/1.1\r\nHost: 127.0.0.1:%s\r\nConnection: close\r\nContent-Type: application/json\r\nAuthorization: Bearer fictional-service\r\nSec-Fetch-Site: same-origin\r\nContent-Length: %s\r\n\r\n%s" "$1" "${#2}" "$2" >&3
        cat <&3
    ' _ "$port" "$payload")
    printf '%s\n' "$response" | python3 -c '
import http.client, io, json, sys
class FixtureSocket:
    def makefile(self, *args, **kwargs):
        return io.BytesIO(sys.stdin.buffer.read())
r = http.client.HTTPResponse(FixtureSocket()); r.begin()
assert r.status == 200 and r.getheader("Cache-Control") == "no-store"
assert r.getheader("Access-Control-Allow-Origin") is None
body = json.loads(r.read(16385))
assert body["id"] == 9
value = body["result"]["structuredContent"]
assert value["ok"] and value["settings"]["revision"] == 8
assert value["settings"]["threshold"] == 0.8
assert value["warnings"] == ["field user_id is unknown and was ignored; known: "]
'
}

serves_native_configured() {
    # The first explicit-port probe completed; use the same verified image
    # without any command override for the configured fixture.
    docker rm "$name" >/dev/null
    fixture_dir=$(mktemp -d)
    fixture=$(python3 - "$fixture_dir" <<'PYTHON'
from pathlib import Path
import runpy, sys
fixture = runpy.run_path("scripts/check_native_server_process.py")["configured_fixture"]
path = fixture(Path(sys.argv[1]), read_enabled=True)
path.chmod(0o444)  # fictional fixture only, readable to image's non-root UID
print(path)
PYTHON
    )
    before=$(sha256sum "$fixture")
    port=18095
    docker run -d --name "$name" --network none --read-only --cap-drop ALL \
        --security-opt no-new-privileges \
        --mount "type=bind,src=$fixture,dst=/fixture.sqlite,readonly" \
        -e USERIO_DB_PATH=/fixture.sqlite -e USERIO_HOST=127.0.0.1 -e USERIO_PORT="$port" \
        -e USERIO_API_TOKEN=fictional-service -e 'USERIO_INBOUND_CONNECTORS=[]' \
        "$image" >/dev/null
    found=''
    for _ in $(seq 30); do
        found=$(docker logs "$name" 2>/dev/null | sed -n 's/^USERIO_NATIVE_LISTEN=127\.0\.0\.1:\([0-9][0-9]*\)$/\1/p')
        if [ -n "$found" ]; then break; fi
        sleep 1
    done
    test "$found" = "$port"
    docker exec "$name" /bin/sh -euc '
        test "$(readlink /proc/1/exe)" = /usr/local/bin/userio-native-server
        test "$(id -u)" = 65532
        if command -v python || command -v python3; then exit 1; fi
    '
    native_request 200 /healthz '{"status":"ok","service":"userio-native-server"}'
    native_request 503 /readyz '{"status":"unavailable","error":"dependencies_unavailable"}'
    native_request 200 /v1/connection-principal '{"user_id":"fictional-configured-owner","username":"fictional-owner","can_manage":false}' 'Bearer fictional-service'
    native_request 503 /v1/connection-principal '{"error":"read service unavailable"}' 'Bearer fictional-wrong'
    native_configured_primary_read
    docker stop --time 5 "$name" >/dev/null
    test "$(docker inspect --format '{{.State.ExitCode}}' "$name")" -eq 0
    test "$(sha256sum "$fixture")" = "$before"
}

case "$target" in
native-server)
    serves_native_bootstrap
    serves_native_configured
    sudo python3 scripts/check_native_stage_image.py "$image"
    ;;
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
