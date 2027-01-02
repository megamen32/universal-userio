import asyncio
import importlib.util
import sys
from pathlib import Path

import pytest

ROOT = Path(__file__).parents[1]
FIXTURE_DIR = ROOT / "tests" / "manual" / "isolated_matrix_media"
sys.path.insert(0, str(FIXTURE_DIR))

spec = importlib.util.spec_from_file_location("isolated_worker_under_test", FIXTURE_DIR / "worker.py")
worker = importlib.util.module_from_spec(spec)
sys.modules[spec.name] = worker
spec.loader.exec_module(worker)

from universal_userio.voice import agentcall_realtime_bridge as voice


class StrictPrepared(dict):
    def __setitem__(self, key, value):
        if type(value) is not voice.PreparedCall:
            raise ValueError("invalid prepared call payload")
        super().__setitem__(key, value)


def test_matrix_worker_prepare_builds_native_prepared_call():
    async def originate(_call_id):
        return None

    prepared = StrictPrepared()
    controller = worker.Controller(object(), prepared, originate=originate)
    asyncio.run(controller.prepare("synthetic greeting", context="synthetic", repeat=1))

    assert len(prepared) == 1
    assert all(type(value) is voice.PreparedCall for value in prepared.values())
