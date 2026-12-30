"""Synthetic fixture for existing bootstrap process acceptance assertions.

Exercises its HTTP response checking with an inert fake connection. No
listener, network, process launch, credentials, or service data.
"""
import importlib.util
import json
from pathlib import Path
from types import SimpleNamespace
from unittest.mock import patch

import pytest

ROOT = Path(__file__).resolve().parents[1]
spec = importlib.util.spec_from_file_location("bootstrap_acceptance", ROOT / "scripts/check_native_server_process.py")
acceptance = importlib.util.module_from_spec(spec)
spec.loader.exec_module(acceptance)


def checked_response(path, status, allow, payload, method="POST"):
    headers = {"Content-Type": "application/json", "Cache-Control": "no-store",
               "X-Content-Type-Options": "nosniff"}
    if allow is not None:
        headers["Allow"] = allow
    response = SimpleNamespace(
        status=status, getheader=lambda key, default=None: headers.get(key, default),
        read=lambda _: json.dumps(payload).encode(),
    )
    fake = SimpleNamespace(request=lambda *args, **kwargs: None,
                           getresponse=lambda: response, close=lambda: None)
    with patch.object(acceptance.http.client, "HTTPConnection", return_value=fake):
        return acceptance.request(0, method, path, status, payload)


def test_required_allow_distinguishes_exact_existing_routes():
    error = {"error": "method_not_allowed"}
    for path in ("/healthz", "/readyz"):
        assert checked_response(path, 405, "GET", error) == error
        for wrong in (None, "", "GET, POST"):
            with pytest.raises(AssertionError, match="Allow"):
                checked_response(path, 405, wrong, error)
    assert checked_response("/v1/accounts", 405, "", error) == error
    with pytest.raises(AssertionError, match="Allow"):
        checked_response("/v1/accounts", 405, "GET", error)
    with pytest.raises(AssertionError, match="Allow"):
        checked_response("/v1/accounts", 405, None, error)


def test_allow_not_added_to_non_405_responses():
    for path, status, payload in (
        ("/healthz", 200, {"status": "ok", "service": "userio-native-server"}),
        ("/readyz", 503, {"status": "unavailable", "error": "dependencies_unavailable"}),
        ("/v1/accounts", 404, {"error": "route_not_available"}),
        ("/healthz", 400, {"error": "local_request_required"}),
    ):
        assert checked_response(path, status, None, payload, method="GET") == payload
        with pytest.raises(AssertionError, match="Allow"):
            checked_response(path, status, "GET", payload, method="GET")
