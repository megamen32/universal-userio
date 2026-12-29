"""One private in-process pure core binding; no connector/effect authority."""
from __future__ import annotations

import importlib
import json
import os
import sys
from types import BuiltinFunctionType, ModuleType
import uuid


def configured_read_evaluator():
    """Select once from trusted runtime configuration; never attempt fallback."""
    mode = os.environ.get("USERIO_CORE_READ_VALIDATION", "rust")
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


def native_batch_evaluator_for(evaluate):
    """Object companion of the *same* selected native evaluator.

    The configured mode and callable are already fixed by the caller.
    Explicitly injected Python byte evaluators (including test fixtures) retain
    their existing contract; a genuine loaded extension cannot silently use
    the old byte path if its object companion is missing or malformed.
    """
    if evaluate is None:
        return None
    try:
        module = sys.modules.get("_userio_core")
        native_callable = (isinstance(evaluate, BuiltinFunctionType)
                           and getattr(evaluate, "__module__", None) == "_userio_core")
        if module is not None and getattr(module, "evaluate", None) is evaluate:
            companion = getattr(module, "evaluate_batch", None)
            if isinstance(evaluate, BuiltinFunctionType):
                # PyO3 registers these as C functions bound to the exact
                # imported module (wrap_pyfunction!(..., module)).
                if (not native_callable or getattr(module, "__name__", None) != "_userio_core"
                        or evaluate.__self__ is not module or evaluate.__name__ != "evaluate"
                        or not isinstance(companion, BuiltinFunctionType)
                        or companion.__self__ is not module
                        or companion.__module__ != "_userio_core"
                        or companion.__name__ != "evaluate_batch"):
                    raise CoreBindingError()
                return companion
            if callable(companion):
                return companion
            if isinstance(module, ModuleType):
                raise CoreBindingError()
        elif native_callable:
            # The extension callable must remain correlated to its module,
            # not pick up a replacement module's evaluator or another path.
            raise CoreBindingError()
        return None
    except Exception:
        raise CoreBindingError() from None


def evaluate_batch(evaluate_many, calls):
    """Call the private object batch binding once; reject an invalid whole batch.

    Each entry has the same v1 request/result envelope as evaluate_result.
    The native object boundary owns JSON-compatible value marshalling; the
    facade verifies each correlated response and returns results in call order.
    Never retry a batch as individual calls or select the Python reference.
    """
    try:
        if type(calls) is not list or not 1 <= len(calls) <= 4096:
            raise CoreBindingError()
        requests = []
        request_ids = []
        for call in calls:
            if type(call) is not tuple or len(call) != 2 or type(call[0]) is not str:
                raise CoreBindingError()
            operation, payload = call
            request_id = uuid.uuid4().hex
            request_ids.append(request_id)
            requests.append({"version": 1, "request_id": request_id,
                             "operation": operation, "input": payload})
        response = evaluate_many(requests)
        if type(response) is not list or len(response) != len(request_ids):
            raise CoreBindingError()
        results = []
        for request_id, row in zip(request_ids, response):
            if (type(row) is not dict or set(row) != {"version", "request_id", "ok", "result"}
                    or not all(type(key) is str for key in row)
                    or type(row["version"]) is not int or row["version"] != 1
                    or type(row["request_id"]) is not str or row["request_id"] != request_id
                    or row["ok"] is not True
                    or type(row["result"]) not in (dict, list, str, int, float, bool, type(None))):
                raise CoreBindingError()
            results.append(row["result"])
        return results
    except Exception:
        # Never leak an evaluator exception or its potentially private request.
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
