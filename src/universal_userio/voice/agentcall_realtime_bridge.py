#!/usr/bin/env python3
"""Compatibility entrypoint for the shared turn-based AgentCall bridge."""

import sys

try:
    from universal_userio.voice.agentcall_bridge.api import *  # noqa: F403
    from universal_userio.voice.agentcall_bridge.listener import main
except ModuleNotFoundError as error:
    if error.name not in {"universal_userio", "universal_userio.voice"}:
        raise
    # The native standalone payload can also run from its sibling files.
    from agentcall_bridge.api import *  # noqa: F403
    from agentcall_bridge.listener import main


# Native SDK adapters import this name even when run as a script. They must
# share prepared speech and exception/progress identities with the listener.
if __name__ == "__main__":
    sys.modules["agentcall_realtime_bridge"] = sys.modules[__name__]


if __name__ == "__main__":
    main()
