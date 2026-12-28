import os
from pathlib import Path
import sys

# Tests replace recognition; nothing here may wait for a real model to load.
os.environ.setdefault("AGENTCALL_STT_WARM_SECONDS", "0")

# The voice modules also run as flat scripts and import each other by bare name.
# Without this path a test passes only after another test has added it.
sys.path.append(str(Path(__file__).resolve().parents[1] / "src/universal_userio/voice"))
