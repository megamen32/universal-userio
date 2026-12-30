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

# Test the native image's actual entrypoint as PID 1; the host-side Python
# parser is only a fixture controller and is not included in the image.
native_request() {
    status=$1 path=$2 expected=$3
    response=$(timeout 5 docker exec "$name" /bin/bash -euc '
        exec 3<>/dev/tcp/127.0.0.1/"$1"
        printf "GET %s HTTP/1.1\r\nHost: 127.0.0.1:%s\r\nConnection: close\r\n\r\n" "$2" "$1" >&3
        cat <&3
    ' _ "$port" "$path")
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
    test "$status" -eq 2  # no implicit port or Python default command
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

case "$target" in
native-server)
    serves_native_bootstrap
    ;;
backend | voice)
    run '/usr/sbin/asterisk -V; /opt/userio-migration-deps/himalaya --version; test -x /usr/local/bin/userio-telegram-grammers; test -x /opt/userio-ocr/userio-ocr; test -x /opt/userio-dion-call-helper'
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
