"""One private in-process pure core binding; no connector/effect authority."""
from __future__ import annotations

import importlib
import json
import os
import uuid


def configured_read_evaluator():
    """Select once from trusted runtime configuration; never attempt fallback."""
    mode = os.environ.get("USERIO_CORE_READ_VALIDATION", "python")
    if mode == "python":
        return None
    if mode != "rust":
        raise ValueError("invalid_core_read_validation")
    try:
        evaluate = importlib.import_module("_userio_core").evaluate
        if not callable(evaluate):
            raise TypeError("not callable")
    except Exception:
        raise RuntimeError("rust_core_binding_unavailable") from None
    return evaluate


def valid_read(evaluate, operation, payload):
    """Use only the correlated, typed result; errors are invalid, not fallback."""
    request_id = uuid.uuid4().hex
    try:
        raw = json.dumps({"version":1,"request_id":request_id,
                          "operation":operation,"input":payload},
                         ensure_ascii=False,allow_nan=False).encode("utf-8")
        response = evaluate(raw)
        if type(response) is not bytes:
            return False
        result = json.loads(response)
        if (type(result) is not dict or set(result) != {"version","request_id","ok","result"}
                or type(result["version"]) is not int or result["version"] != 1
                or result["request_id"] != request_id or result["ok"] is not True):
            return False
        outcome = result["result"]
        return type(outcome) is dict and set(outcome) == {"valid"} and outcome["valid"] is True
    except Exception:
        # Never report binder exceptions/payloads, which may contain private data.
        return False
