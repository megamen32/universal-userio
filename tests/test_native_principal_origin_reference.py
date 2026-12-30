"""Existing verifier origin-erasure acceptance fixture.

Fictional configured credentials and sessions exist only inside an in-memory
store. Actual handler methods run in-process with no socket/listener, provider
call or mocked authentication decision. No credential is printed or retained.
"""
import os
from types import SimpleNamespace
from unittest.mock import patch
from urllib.parse import parse_qs, urlparse

from test_rust_verified_read_admission_reference import _gate
from universal_userio.http_api import handler
from universal_userio.inbound_connector import authenticate
from universal_userio.personal_tokens import PersonalTokens
from universal_userio.service import UserIOService
from universal_userio.store import SQLiteUserIOStore
from universal_userio.token_permissions import (
    meeting_recorder_http_allowed, read_only_http_allowed,
)


def test_existing_verified_principal_erases_interactive_vs_proxy_origin():
    # Keep every real deployment setting out of this synthetic acceptance run.
    with patch.dict(os.environ, {"USERIO_CORE_READ_VALIDATION": "python",
                                 "USERIO_INBOUND_CONNECTORS": "[]",
                                 "USERIO_AUTO_ACCOUNT_HOSTS": ""}, clear=True):
        store = SQLiteUserIOStore(":memory:")
        try:
            owner = store.owner()
            session = store.create_oauth_session(owner.user_id)
            named = PersonalTokens(store)
            readonly = named.create(owner.user_id, "fixture-reader", scope="read_only")
            recorder = named.create(owner.user_id, "fixture-recorder", scope="meeting_recording")
            service = UserIOService(store, object(), object())
            service_fixture = "fictional-service-only"
            proxy_fixture = "fictional-proxy-only"
            handler_type = handler(service, token=service_fixture,
                                   trusted_proxy_token=proxy_fixture)

            def request(headers):
                # Deliberately skip BaseHTTPRequestHandler.__init__: no socket.
                req = object.__new__(handler_type)
                req.headers = headers
                req.command = "GET"
                req.path = "/v1/conversations"
                req.replies = []
                req._reply = lambda status, body: req.replies.append((status, body))
                return req

            interactive = request({"Cookie": "userio_web_session=" + session})
            proxied = request({"X-UserIO-Authenticated": "1",
                               "X-UserIO-Proxy-Token": proxy_fixture})
            service_request = request({"Authorization": "Bearer " + service_fixture})
            reader_request = request({"Authorization": "Bearer " + readonly["token"]})
            recorder_request = request({"Authorization": "Bearer " + recorder["token"]})
            absent = request({})

            # These are actual verifier results, not caller-asserted identities.
            direct_principal = interactive._principal()
            proxy_principal = proxied._principal(allow_proxy=True)
            assert direct_principal is not None
            assert not direct_principal.service_account
            assert not direct_principal.read_only
            assert proxied._principal() is None
            # The current UserPrincipal DTO has erased which trusted branch
            # supplied it. Do not equate bare principal equality to origin.
            assert direct_principal == proxy_principal

            service_principal = service_request._principal()
            reader_principal = reader_request._principal()
            recorder_principal = recorder_request._principal()
            assert service_principal.user_id == direct_principal.user_id
            assert service_principal.service_account
            assert reader_principal.user_id == direct_principal.user_id
            assert reader_principal.read_only and not reader_principal.meeting_recorder
            assert recorder_principal.user_id == direct_principal.user_id
            assert recorder_principal.meeting_recorder
            assert absent._principal(allow_proxy=True) is None

            # Execute the existing outer GET gate using these actual verified
            # requests and a real empty synthetic inbound registry. No fake
            # principal function or mocked verifier result.
            scope = {
                "parse_qs": parse_qs, "urlparse": urlparse,
                "authenticate": authenticate, "inbound_connectors": (),
                "meeting_recorder_http_allowed": meeting_recorder_http_allowed,
                "read_only_http_allowed": read_only_http_allowed,
                "service": SimpleNamespace(_store=store),
            }
            exec(_gate("conversations"), scope)
            for req in (interactive, proxied, service_request, reader_request):
                scope["gate"](req)
                assert req.replies == []
            scope["gate"](recorder_request)
            assert recorder_request.replies == [(403, {"error": "meeting_recording_scope_only"})]
            scope["gate"](absent)
            assert absent.replies == [(401, {"error": "unauthorized"})]
        finally:
            store.close()


def test_existing_principal_stage_order_with_isolated_store():
    # Conflicting independently valid synthetic identities establish actual
    # precedence without mocking any verifier or touching a real account.
    with patch.dict(os.environ, {"USERIO_CORE_READ_VALIDATION": "python",
                                 "USERIO_INBOUND_CONNECTORS": "[]",
                                 "USERIO_AUTO_ACCOUNT_HOSTS": "fixture.invalid"},
                    clear=True):
        store = SQLiteUserIOStore(":memory:")
        try:
            owner = store.owner()
            session = store.create_oauth_session(owner.user_id)
            named = PersonalTokens(store)
            readonly = named.create(owner.user_id, "fixture-priority", scope="read_only")
            service = UserIOService(store, object(), object())
            service_fixture = "synthetic-priority-service"
            proxy_fixture = "synthetic-priority-proxy"
            handler_type = handler(service, token=service_fixture,
                                   trusted_proxy_token=proxy_fixture)

            def request(headers):
                req = object.__new__(handler_type)
                req.headers = headers
                req.command = "GET"
                req.path = "/v1/conversations"
                return req

            common = {"Host": "fixture.invalid",
                      "X-UserIO-Authenticated": "1",
                      "X-UserIO-Proxy-Token": proxy_fixture}
            session_header = {"Cookie": "userio_web_session=" + session}
            # Upper stages prevent anonymous creation (including its cookie).
            req = request({**common, **session_header,
                           "Authorization": "Bearer " + service_fixture})
            assert req._principal(allow_proxy=True).service_account
            assert not hasattr(req, "_auto_account_cookie")
            req = request({**common, **session_header,
                           "Authorization": "Bearer " + readonly["token"]})
            result = req._principal(allow_proxy=True)
            assert result.read_only and not result.service_account
            assert not hasattr(req, "_auto_account_cookie")
            req = request({**common, **session_header})
            result = req._principal(allow_proxy=True)
            assert result.user_id == owner.user_id and not result.service_account
            assert not hasattr(req, "_auto_account_cookie")
            req = request(common)
            result = req._principal(allow_proxy=True)
            assert result is not None and result.user_id != owner.user_id
            assert hasattr(req, "_auto_account_cookie")
            # An ineligible visitor host leaves proxy to its own route policy.
            req = request({**common, "Host": "other.invalid"})
            assert req._principal(allow_proxy=False) is None
            assert req._principal(allow_proxy=True).user_id == owner.user_id
        finally:
            store.close()


def test_actual_configured_and_stored_collision_priority_in_isolated_fixture():
    # The same fictional value exists in both configured and stored stages.
    # This proves actual legacy short circuit without a real credential.
    import hashlib
    import pytest
    with patch.dict(os.environ, {"USERIO_CORE_READ_VALIDATION": "python",
                                 "USERIO_INBOUND_CONNECTORS": "[]",
                                 "USERIO_AUTO_ACCOUNT_HOSTS": ""}, clear=True):
        store = SQLiteUserIOStore(":memory:")
        try:
            owner = store.owner()
            configured = "fictional-stage-service"
            stored = "fictional-stage-stored"
            for ident, value in (("fixture-overlap", configured), ("fixture-stored", stored)):
                store._connection.execute(
                    "INSERT INTO api_tokens(id,user_id,token_hash,created_at,kind,token_type,scope)"
                    " VALUES(?,?,?,?,?,?,?)",
                    (ident, owner.user_id, hashlib.sha256(value.encode()).digest(),
                     0, "personal", "access", "read_only"),
                )
            assert store.authenticate_token(configured).read_only
            service = UserIOService(store, object(), object())
            handler_type = handler(service, token=configured)

            def request(value):
                req = object.__new__(handler_type)
                req.headers = {"Authorization": value}
                return req

            result = request("Bearer " + configured)._principal()
            assert result.service_account and not result.read_only
            result = request("Bearer  " + stored + "  ")._principal()
            assert result.read_only and result.token_id == "fixture-stored"
            assert request("Bearer fictional-absent")._principal() is None
            # A matching configured credential whose owner lookup is unavailable
            # does not fall through to the overlapping stored row.
            store._connection.execute("DELETE FROM settings WHERE key='service_owner_user_id'")
            with pytest.raises(RuntimeError):
                request("Bearer " + configured)._principal()
        finally:
            store.close()
