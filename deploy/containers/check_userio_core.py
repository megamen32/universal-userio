"""Image-build smoke test for the actual private ABI3 artifact, not activation."""
import hashlib
import json
from pathlib import Path
import sysconfig


def check():
    import _userio_core

    expected_path = Path(sysconfig.get_path("platlib")) / "_userio_core.abi3.so"
    if Path(_userio_core.__file__).resolve() != expected_path.resolve():
        raise RuntimeError("unexpected installed native core location")
    for valid, result in ((True, {"chat": {}}), (False, {"message": {}})):
        request = {"version": 1, "request_id": "image-core-check",
                   "operation": "read.validate_one",
                   "input": {"target": {"chat_id": "fixture"}, "result": result}}
        response = json.loads(_userio_core.evaluate(json.dumps(request).encode()))
        if response != {"version": 1, "request_id": "image-core-check", "ok": True,
                        "result": {"valid": valid}}:
            raise RuntimeError("installed native core read-contract mismatch")
    return {"native_core_abi3_sha256": hashlib.sha256(expected_path.read_bytes()).hexdigest()}


if __name__ == "__main__":
    print(json.dumps(check()))
