"""Conservative public-clone image dependency selector (stdlib only)."""
from __future__ import annotations

import hashlib
import json
import os
import subprocess
from pathlib import Path

ALL = ("backend", "voice", "frontend", "portable-voice")
BACKEND = ("backend", "voice")  # Dockerfile: FROM backend AS voice
PORTABLE = ("portable-voice",)
FRONTEND = ("frontend",)
# Exact reviewed build context. Changes to either file fail open until the
# dependency closure is reviewed again. Dockerfile changes themselves run all.
REVIEWED = {
    "Dockerfile": "dc4f81929f5d409b114dece44b0c24b9578b8f9bc344c8d19fb94534b898426e",
    ".dockerignore": "3ae629a5e9d0e6d9a496964d84d65033fd5aca7daecb9958dbf003db7be09b51",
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
        # Static is contained in all three Python images too (COPY src).
        return ALL
    if path.startswith("src/") or path == "pyproject.toml":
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
    if path in {"deploy/containers/check_userio_core.py", "deploy/containers/release.json",
                "deploy/universal-userio-gmail-password", "deploy/matrix-provider-bridge/bridge.py"}:
        return BACKEND
    if path.startswith(("deploy/whatsapp-qr-connector/", "tools/dion-call-helper/",
                        "tools/userio-ocr/", "tools/userio-archive-intake/",
                        "connectors/telegram-grammers/")):
        return BACKEND
    for crate in ("rust/userio-core/", "rust/userio-core-python/"):
        if path.startswith(crate):
            relative = path[len(crate):]
            if relative in {"Cargo.toml", "Cargo.lock"} or relative.startswith("src/"):
                return BACKEND
            if relative.startswith("tests/") or relative == "README.md":
                return ()  # not copied by the Dockerfile
            return ALL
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
