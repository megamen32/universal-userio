import os

# Tests replace recognition; nothing here may wait for a real model to load.
os.environ.setdefault("AGENTCALL_STT_WARM_SECONDS", "0")
