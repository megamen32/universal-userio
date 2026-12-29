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


class CoreBindingError(ValueError):
    """The selected pure evaluator did not return a valid correlated result."""

    def __init__(self):
        super().__init__("unknown")


def evaluate_result(evaluate, operation, payload):
    """One local request/response path shared by all migrated pure calls."""
    request_id = uuid.uuid4().hex
    try:
        raw = json.dumps({"version":1,"request_id":request_id,
                          "operation":operation,"input":payload},
                         ensure_ascii=False,allow_nan=False).encode("utf-8")
        response = evaluate(raw)
        if type(response) is not bytes:
            raise CoreBindingError()
        result = json.loads(response)
        if (type(result) is not dict or set(result) != {"version","request_id","ok","result"}
                or type(result["version"]) is not int or result["version"] != 1
                or result["request_id"] != request_id or result["ok"] is not True):
            raise CoreBindingError()
        return result["result"]
    except Exception:
        # Never report binder exceptions/payloads, which may contain private data.
        raise CoreBindingError() from None


def valid_read(evaluate, operation, payload):
    """Use only the correlated, typed result; errors are invalid, not fallback."""
    try:
        outcome = evaluate_result(evaluate, operation, payload)
        return type(outcome) is dict and set(outcome) == {"valid"} and outcome["valid"] is True
    except CoreBindingError:
        return False


def store_read_evaluator(store):
    """The registry's selected evaluator is composed once into the shared store."""
    return getattr(store, "_core_read_evaluator", None)
