"""Conservative public-clone image dependency selector (stdlib only)."""
from __future__ import annotations

import hashlib
import json
import os
import subprocess
from pathlib import Path

LEGACY_IMAGES = ("backend", "voice", "frontend", "portable-voice")
ALL = LEGACY_IMAGES + ("native-server",)
BACKEND = ("backend", "voice")  # Dockerfile: FROM backend AS voice
PORTABLE = ("portable-voice",)
FRONTEND = ("frontend",)
# Exact reviewed build context. Changes to either file fail open until the
# dependency closure is reviewed again. Dockerfile changes themselves run all.
REVIEWED = {
    "Dockerfile": "05a050e9f51cbc3e06b769ced6d90395a78e352e6ab2ae96db3ede3da7e9f070",
    ".dockerignore": "77c6f62012c0e4d25e7a032f6d0a6400622d6bd13898a9a06eeb47b5c4bf824f",
}


def affected(path: str) -> tuple[str, ...]:
    if path in {
        "Dockerfile", ".dockerignore", "compose.yaml",
        ".github/workflows/public-build.yml", "tools/select_image_targets.py",
        "tests/public_image_smoke.sh", "scripts/container_release.py",
        "scripts/runtime_release.py",
    }:
        return ALL
    if path.startswith("src/universal_userio/static/"):
        # Exact staged frontend embedded sources also rebuild the native candidate.
        if path in {
            'src/universal_userio/static/index.html',
            'src/universal_userio/static/landing.html',
            'src/universal_userio/static/connect-accounts.html',
            'src/universal_userio/static/docs.html',
            'src/universal_userio/static/connect-mcp.html',
            'src/universal_userio/static/connect-phone.html',
            'src/universal_userio/static/assets/userio-onboarding.css',
            'src/universal_userio/static/assets/userio-onboarding-theme.js',
            'src/universal_userio/static/assets/index-BxuAv54N.js',
            'src/universal_userio/static/assets/index-DClPV7ZK.css',
            'src/universal_userio/static/assets/geist-cyrillic-ext-wght-normal-DjL33-gN.woff2',
            'src/universal_userio/static/assets/geist-cyrillic-wght-normal-BEAKL7Jp.woff2',
            'src/universal_userio/static/assets/geist-latin-ext-wght-normal-DC-KSUi6.woff2',
            'src/universal_userio/static/assets/geist-latin-wght-normal-BgDaEnEv.woff2',
            'src/universal_userio/static/assets/geist-vietnamese-wght-normal-6IgcOCM7.woff2',
        }:
            return ALL
        return LEGACY_IMAGES
    if path.startswith("src/") or path in {"pyproject.toml", "setup.cfg", "MANIFEST.in"}:
        return BACKEND + PORTABLE
    if path.startswith("web/") or path == "deploy/containers/frontend.conf":
        return FRONTEND
    if path == "deploy/containers/requirements-voice.txt":
        return ("voice",)
    if path in {"deploy/containers/requirements-portable-voice.txt",
                "deploy/containers/portable-release.json"}:
        return PORTABLE
    if path == "deploy/containers/requirements.txt" or path.startswith("deploy/containers/external/"):
        return BACKEND + PORTABLE
    if path in {"deploy/containers/check_userio_core.py", "deploy/containers/check_userio_native_server.py", "deploy/containers/release.json",
                "deploy/universal-userio-gmail-password", "deploy/matrix-provider-bridge/bridge.py"}:
        return BACKEND
    if path.startswith("connectors/telegram-grammers/"):
        return BACKEND + ("native-server",)
    if path.startswith(("deploy/whatsapp-qr-connector/", "tools/dion-call-helper/",
                        "tools/userio-ocr/", "tools/userio-archive-intake/")):
        return BACKEND
    # The locked native wheel copies this Unicode dataset into its build
    # context and backend provenance; native standalone also links this crate.
    if path.startswith("rust/userio-core/tests/fixtures/unicode-15.0.0/"):
        return BACKEND + PORTABLE + ("native-server",)
    # The selected native image's public smoke consumes these synthetic
    # fixture inputs on the host; they are not embedded into the image.
    if path == "rust/userio-read-store/tests/fixtures/core_read_schema.json":
        return ("native-server",)
    if path.startswith("rust/userio-read-store/"):
        relative = path.removeprefix("rust/userio-read-store/")
        if relative in {"Cargo.toml", "Cargo.lock"} or relative.startswith("src/"):
            return BACKEND + ("native-server",)
        if relative.startswith(("tests/", "fixtures/")) or relative == "README.md":
            return ()
        return ALL
    if path.startswith(("rust/userio-provider-http/", "rust/userio-max-adapter/", "rust/userio-yandex-adapter/")):
        relative = path.split("/", 2)[2]
        if relative in {"Cargo.toml", "Cargo.lock"} or relative.startswith("src/"):
            return BACKEND + ("native-server",)
        if relative.startswith(("tests/", "fixtures/")) or relative == "README.md":
            return ()
        return ALL
    if path.startswith("rust/userio-native-server/"):
        relative = path.removeprefix("rust/userio-native-server/")
        if relative in {"Cargo.toml", "Cargo.lock"} or relative.startswith("src/"):
            return BACKEND + ("native-server",)
        if relative.startswith("tests/") or relative == "README.md":
            return ()
        return ALL
    # The reusable stdio facade is copied into backend and inherited by voice;
    # neither standalone native-server nor portable-voice includes it.
    if path.startswith("rust/userio-mcp-facade/"):
        relative = path.removeprefix("rust/userio-mcp-facade/")
        if relative in {"Cargo.toml", "Cargo.lock"} or relative.startswith("src/"):
            return BACKEND
        if relative.startswith("tests/") or relative == "README.md":
            return ()
        return ALL
    for crate in ("rust/userio-core/", "rust/userio-core-python/"):
        if path.startswith(crate):
            relative = path[len(crate):]
            if relative in {"Cargo.toml", "Cargo.lock"} or relative.startswith("src/"):
                return BACKEND + PORTABLE + (("native-server",) if crate == "rust/userio-core/" else ())
            if relative.startswith("tests/") or relative == "README.md":
                return ()  # not copied by the Dockerfile
            return ALL
    if path == "scripts/userio_hermes_dispatcher.py" or path.startswith("scripts/userio_hermes_dispatcher_lib/"):
        return BACKEND + PORTABLE
    if path == "scripts/check_installed_native_core.py":
        return BACKEND + PORTABLE
    if path == "scripts/check_native_server_process.py":
        return PORTABLE + ("native-server",)
    if path.startswith("scripts/"):
        return PORTABLE  # portable image copies all scripts
    if path.startswith(("tests/", "docs/", ".planning/")):
        return ()  # full test job still runs
    # Unreviewed inputs, new dependencies, other deploy/CI paths: fail open.
    return ALL


def select(paths: list[str]) -> tuple[str, ...]:
    targets = {target for path in paths for target in affected(path)}
    return tuple(target for target in ALL if target in targets)


def choose(repo: Path, env: dict[str, str]) -> tuple[tuple[str, ...], str]:
    def git(*args):
        return subprocess.check_output(["git", "-C", str(repo), *args], stderr=subprocess.DEVNULL)

    try:
        if env.get("GITHUB_EVENT_NAME") != "pull_request":
            return ALL, "full_non_pr"
        base, head = env["BASE"], env["GITHUB_SHA"]
        if not base or not head or git("rev-parse", "HEAD").decode().strip() != head:
            return ALL, "unverified_head"
        git("merge-base", "--is-ancestor", base, head)
        for path, digest in REVIEWED.items():
            if hashlib.sha256(git("show", f"{head}:{path}")).hexdigest() != digest:
                return ALL, "unreviewed_build_context"
        raw = git("diff", "--name-only", "-z", "--no-renames", base, head, "--")
        paths = [p.decode("utf-8", errors="strict") for p in raw.split(b"\0") if p]
        return select(paths), "reviewed_pr_inputs"
    except (OSError, KeyError, ValueError, subprocess.CalledProcessError):
        return ALL, "unverified_diff"


def main() -> None:
    targets, reason = choose(Path.cwd(), dict(os.environ))
    print(json.dumps({"targets": targets, "reason": reason}))
    with open(os.environ["GITHUB_OUTPUT"], "a", encoding="utf-8") as output:
        output.write(f"images={str(bool(targets)).lower()}\n")
        output.write("targets=" + json.dumps(targets, separators=(",", ":")) + "\n")


if __name__ == "__main__":
    main()
