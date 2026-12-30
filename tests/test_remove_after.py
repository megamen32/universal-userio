"""Code kept only for a while carries "REMOVE_AFTER YYYY-MM-DD: what to remove". Past that day this check
fails and names it. The image build runs it too: python3 tests/test_remove_after.py"""
import datetime
import os
import pathlib
import re

SOURCES = pathlib.Path(__file__).resolve().parents[1] / "src"


# Explicit first-party runtime roots; do not walk web, generated bundles, vendor
# trees, dependencies, fixtures, tests, or the complete checkout.
RUNTIME_ROOTS = {
    "src": {".py"},
    "deploy/telegram-qr-connector": {".js", ".mjs", ".cjs", ".ts"},
    "deploy/whatsapp-qr-connector": {".js", ".mjs", ".cjs", ".ts"},
    "deploy/whatsapp-bridge": {".js", ".mjs", ".cjs", ".ts"},
    "deploy/byok-bridge": {".js", ".mjs", ".cjs", ".ts"},
    "deploy/matrix-provider-bridge": {".py"},
    "extensions/vk-inbox/content": {".js", ".mjs", ".ts"},
    "extensions/vk-inbox/lib": {".js", ".mjs", ".ts"},
    "internal/dioncall": {".go"},
    "tools/dion-call-helper": {".go"},
}
RUNTIME_FILES = (
    "deploy/agent-browser-userio-chrome.sh",
    "deploy/universal-userio-gmail-password",
    "deploy/activate-userio-voice.py",
    "deploy/install-telegram-call-runtime.py",
    "deploy/install-telemost.py",
    "extensions/vk-inbox/background.js",
    "scripts/vk_extension_gateway.mjs",
    "tools/userio-ocr/download-models.sh",
)
EXCLUDED_DIRS = {
    ".git", ".venv", "__pycache__", "node_modules", "vendor", "third_party",
    "dist", "build", "generated", "static", "fixtures", "tests",
}


def runtime_sources(root: pathlib.Path):
    for name in RUNTIME_FILES:
        path = root / name
        if path.is_file() and not path.is_symlink():
            yield path
    for name, suffixes in RUNTIME_ROOTS.items():
        directory = root / name
        if directory.is_symlink() or not directory.is_dir():
            continue
        for location, dirs, names in os.walk(directory, followlinks=False):
            dirs[:] = [d for d in dirs if d not in EXCLUDED_DIRS and not d.startswith(".")]
            for filename in names:
                path = pathlib.Path(location) / filename
                if (path.suffix in suffixes and not path.is_symlink()
                        and not filename.startswith("test_")
                        and not path.stem.endswith(("_test", ".test", ".spec"))):
                    yield path


def overdue(today: datetime.date) -> list[str]:
    root = SOURCES.parent
    return [f"{path.relative_to(root)}:{number}: {line.strip()}"
            for path in sorted(runtime_sources(root))
            for number, line in enumerate(path.read_text(encoding="utf-8").splitlines(), 1)
            for day in re.findall(r"REMOVE_AFTER (\d{4}-\d{2}-\d{2})", line)
            if datetime.date.fromisoformat(day) < today]


def test_nothing_is_kept_past_its_day():
    assert not overdue(datetime.date.today())


def test_an_old_mark_is_found():
    assert any("semantic_index.py" in line for line in overdue(datetime.date(2100, 1, 1)))


def test_runtime_marker_scope():
    from tempfile import TemporaryDirectory
    from unittest.mock import patch

    today = datetime.date(2027, 2, 1)
    included = [
        "src/universal_userio/old.py",
        "deploy/telegram-qr-connector/server.mjs",
        "deploy/whatsapp-bridge/bridge.js",
        "deploy/whatsapp-qr-connector/server.mjs",
        "deploy/byok-bridge/server.ts",
        "deploy/matrix-provider-bridge/bridge.py",
        "deploy/agent-browser-userio-chrome.sh",
        "deploy/universal-userio-gmail-password",
        "extensions/vk-inbox/background.js",
        "extensions/vk-inbox/lib/userio.js",
        "scripts/vk_extension_gateway.mjs",
        "internal/dioncall/lifecycle.go",
        "tools/dion-call-helper/main.go",
    ]
    excluded = [
        "web/src/old.ts",
        "src/universal_userio/static/assets/bundle.js",
        "deploy/telegram-qr-connector/node_modules/dep/old.js",
        "deploy/telegram-qr-connector/vendor/old.js",
        "deploy/telegram-qr-connector/generated/old.js",
        "deploy/telegram-qr-connector/fixtures/old.mjs",
        "deploy/telegram-qr-connector/server.test.mjs",
        "deploy/matrix-provider-bridge/test_bridge.py",
        "internal/dioncall/lifecycle_test.go",
        "extensions/vk-inbox/popup.js",
        "tools/dion-call-helper/main_test.go",
    ]
    with TemporaryDirectory() as tmp:
        root = pathlib.Path(tmp)
        for name in included + excluded:
            path = root / name
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_text("# REMOVE_AFTER 2027-01-31: retire old implementation\n", encoding="utf-8")
        (root / "deploy/byok-bridge/future.ts").write_text(
            "// REMOVE_AFTER 2027-02-02: future migration\n"
            "// REMOVE_AFTER 2027-02-01: still within the removal day\n", encoding="utf-8")
        with patch.dict(globals(), {"SOURCES": root / "src"}):
            actual = overdue(today)
        assert sorted(line.split(":1:", 1)[0] for line in actual) == sorted(included)


if __name__ == "__main__":
    late = overdue(datetime.date.today())
    raise SystemExit("Time to remove:\n" + "\n".join(late) if late else 0)
