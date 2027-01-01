import os
from pathlib import Path
import sys

# Tests replace recognition; nothing here may wait for a real model to load.
os.environ.setdefault("AGENTCALL_STT_WARM_SECONDS", "0")

# Source-only tests intentionally exercise the temporary Python reference.
# Native parity and default-startup tests explicitly select or unset this mode.
os.environ.setdefault("USERIO_CORE_READ_VALIDATION", "python")

# The voice modules also run as flat scripts and import each other by bare name.
# Without this path a test passes only after another test has added it.
sys.path.append(str(Path(__file__).resolve().parents[1] / "src/universal_userio/voice"))

# Opt-in only: the store-lock sweep runs other test modules with this report path set.
if os.environ.get("USERIO_LOCK_PROBE_REPORT"):
    sys.path.insert(0, str(Path(__file__).resolve().parent))
    from connection_lock_probe import install_from_environment

    install_from_environment()
