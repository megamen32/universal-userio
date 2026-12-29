"""Installed-package acceptance for the mandatory native functional core.

Run with an isolated interpreter from outside the checkout, no mode override.
Only synthetic pure read-contract values are evaluated; no provider or service.
"""
import hashlib
from importlib import machinery, metadata
import json
import os
from pathlib import Path
import sys
import sysconfig


def check():
    if not sys.flags.isolated or "USERIO_CORE_READ_VALIDATION" in os.environ:
        raise RuntimeError("native package check requires python -I and the default mode")

    import _userio_core
    from universal_userio.rust_core_binding import configured_read_evaluator, evaluate_result

    artifact = Path(_userio_core.__file__).resolve(strict=True)
    platlib = Path(sysconfig.get_path("platlib")).resolve(strict=True)
    expected_names = {"_userio_core" + suffix for suffix in machinery.EXTENSION_SUFFIXES}
    if artifact.parent != platlib or artifact.name not in expected_names:
        raise RuntimeError("native core must be installed as a platform extension")

    distribution = metadata.distribution("universal-userio")
    record = distribution.files
    if not record or not any(
        distribution.locate_file(entry).resolve() == artifact for entry in record
    ):
        raise RuntimeError("native core is not owned by the installed distribution")

    evaluate = configured_read_evaluator()
    if evaluate is not _userio_core.evaluate:
        raise RuntimeError("default core did not select installed Rust evaluator")
    for valid, result in ((True, {"chat": {}}), (False, {"message": {}})):
        answer = evaluate_result(evaluate, "read.validate_one", {
            "target": {"chat_id": "fixture"}, "result": result,
        })
        if (type(answer) is not dict or set(answer) != {"valid"}
                or answer["valid"] is not valid):
            raise RuntimeError("installed native core disagrees with synthetic contract")
    return {"package": distribution.metadata["Name"], "mode": "rust",
            "installed_native_sha256": hashlib.sha256(artifact.read_bytes()).hexdigest()}


if __name__ == "__main__":
    print(json.dumps(check()))
