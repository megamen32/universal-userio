import subprocess
import sys


def test_service_starts_without_optional_max_dependency(tmp_path):
    script = '''
import builtins
original = builtins.__import__
def guarded(name, *args, **kwargs):
    if name == "websocket":
        raise ModuleNotFoundError("optional websocket unavailable")
    return original(name, *args, **kwargs)
builtins.__import__ = guarded
from universal_userio.service import UserIOService
from universal_userio.store import SQLiteUserIOStore
store = SQLiteUserIOStore(":memory:")
UserIOService(store, None, None)
store.close()
'''
    subprocess.run([sys.executable, '-c', script], check=True, cwd=tmp_path)
