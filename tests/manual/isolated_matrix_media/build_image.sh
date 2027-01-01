#!/usr/bin/env bash
# Build the QA image with the same locked native wheel as production.
set -euo pipefail
cd "$(git rev-parse --show-toplevel)"
source=$(git rev-parse HEAD)
[[ "$source" =~ ^[0-9a-f]{40}$ ]]
# A review must identify the exact source for both build steps.
if [[ -n "$(git status --porcelain --untracked-files=normal)" ]]; then
    echo 'QA image requires a clean reviewed checkout' >&2
    exit 1
fi
scratch=$(mktemp -d)
carrier=''
cleanup() {
    if [[ -n "$carrier" ]]; then docker rm "$carrier" >/dev/null || true; fi
    rm -rf "$scratch"
}
trap cleanup EXIT
mkdir "$scratch/wheel"
# Reuse the production Dockerfile's actual ABI3 build; do not copy its recipe
# or a host extension into this separate acceptance image.
DOCKER_BUILDKIT=1 docker build --platform linux/amd64 --target native-core-wheel \
    --label "org.opencontainers.image.revision=$source" --iidfile "$scratch/wheel-image-id" .
wheel_image=$(cat "$scratch/wheel-image-id")
[[ "$wheel_image" =~ ^sha256:[0-9a-f]{64}$ ]]
test "$(docker image inspect --format '{{index .Config.Labels "org.opencontainers.image.revision"}}' "$wheel_image")" = "$source"
# The stopped container is only a carrier for the canonical build output.
carrier=$(docker create "$wheel_image" /bin/true)
docker cp "$carrier:/out/userio-wheel/." "$scratch/wheel/"
shopt -s nullglob
wheels=("$scratch/wheel/"*.whl)
[[ ${#wheels[@]} -eq 1 && -f "${wheels[0]}" && ! -L "${wheels[0]}" ]]
test "$(git rev-parse HEAD)" = "$source"
if [[ -n "$(git status --porcelain --untracked-files=normal)" ]]; then
    echo 'QA image source changed during wheel build' >&2
    exit 1
fi
DOCKER_BUILDKIT=1 docker build --platform linux/amd64 \
    --build-context qa-native-wheel="$scratch/wheel" \
    --label "org.opencontainers.image.revision=$source" \
    -f tests/manual/isolated_matrix_media/Dockerfile -t userio-matrix-media-qa:local .
