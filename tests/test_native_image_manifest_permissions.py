"""Public native image manifest permission recipe without Docker."""
from pathlib import Path
import subprocess

ROOT = Path(__file__).resolve().parents[1]


def test_native_runtime_manifest_recipe_is_readable_for_nonroot_runtime(tmp_path):
    """Run the actual final-stage manifest recipe with restrictive preexisting
    package directory modes and umask. No binaries, Docker or provider calls.
    """
    import stat

    docker = (ROOT / "Dockerfile").read_text()
    stage = docker.split("FROM debian:trixie-slim AS native-server\n", 1)[1].split("\nFROM ", 1)[0]
    assert "USER 65532:65532" in stage
    # The manifest generation is after the connector link check and before USER.
    recipe = stage.split("    && rm /tmp/telegram-connector-libs \\\n", 1)[1].split("\nUSER ", 1)[0]
    recipe = recipe.removeprefix("    && ")
    public = "/opt/universal-userio"
    source = f"{public}/native-core-source"
    crates = ("userio-native-server", "userio-core", "userio-read-store",
              "userio-provider-http", "userio-max-adapter", "userio-yandex-adapter")
    dirs = ("/opt/userio-telegram-grammers", public, source, f"{source}/rust",
            *(f"{source}/rust/{crate}" for crate in crates),
            f"{public}/src", f"{public}/src/universal_userio")
    # Synthetic root-owned public source package. Run as the test owner; mode
    # bits prove that a different uid (65532 in the image) can traverse/read.
    for directory in dirs:
        (tmp_path / directory.lstrip("/")).mkdir(parents=True, exist_ok=True)
    files = ("/usr/local/bin/userio-native-server", "/usr/local/bin/userio-telegram-grammers",
             "/opt/userio-telegram-grammers/Cargo.toml",
             *(f"{source}/rust/{crate}/Cargo.toml" for crate in crates),
             f"{public}/src/universal_userio/static/index.html")
    for file in files:
        target = tmp_path / file.lstrip("/")
        target.parent.mkdir(parents=True, exist_ok=True)
        target.write_text("fictional package file\n")
        target.chmod(0o644)
    for directory in dirs:
        (tmp_path / directory.lstrip("/")).chmod(0o700)
    recipe = recipe.replace("/opt/", f"{tmp_path}/opt/").replace("/usr/local/bin/", f"{tmp_path}/usr/local/bin/")
    subprocess.run(["/bin/sh", "-euc", "umask 077\n" + recipe], check=True, timeout=10)
    actual_modes = {directory: stat.S_IMODE((tmp_path / directory.lstrip("/")).stat().st_mode)
                    for directory in dirs}
    expected_modes = dict.fromkeys(dirs, 0o755)
    for name in ("native-server.sha256", "native-server-sources.sha256"):
        manifest = tmp_path / source.lstrip("/") / name
        actual_modes[name] = stat.S_IMODE(manifest.stat().st_mode)
        expected_modes[name] = 0o644
        subprocess.run(["sha256sum", "-c", "--quiet", str(manifest)], check=True, timeout=10)
    assert actual_modes == expected_modes
