"""OAuth grant-family persistence and visible-chat write admission over HTTP."""
import base64
import hashlib
import json
import threading
from http.server import ThreadingHTTPServer
from urllib.error import HTTPError
from urllib.parse import urlencode
from urllib.request import Request, urlopen

from universal_userio.contracts import ConversationPolicy, InboxMessage
from universal_userio.http_api import handler
from universal_userio.personal_tokens import PersonalTokens
from universal_userio.service import UserIOService
from universal_userio.store import SQLiteUserIOStore


class FakeGmail:
    def __init__(self):
        self.sent = []

    def send_reply(self, **args):
        self.sent.append(args)
        return "himalaya:synthetic-receipt"

    send_message = send_reply


def create_fixture(tmp_path):
    store = SQLiteUserIOStore(tmp_path / "visibility.sqlite")
    owner = store.seed_owner("fixture-owner", "synthetic-password")
    owner, login = store.login("fixture-owner", "synthetic-password")
    other, other_login = store.create_user("fixture-other", "synthetic-password")
    for user in (owner, other):
        store.register_account(account_id="gmail-test", provider="gmail", display_name="Fixture",
                               can_read=True, can_reply=True, credential_ref="himalaya:test", user_id=user.user_id)
        store.bind_channel_route(user_id=user.user_id, source="gmail:test", route_id="gmail-read-only")
        for cid, date in (("visible", 1), ("hidden", 2)):
            store.ingest(InboxMessage("gmail:test", f"fixture-{cid}", cid + "@example.invalid",
                                     "needle", date, peer_id=cid + "@example.invalid"),
                         conversation_id=cid, policy=ConversationPolicy("gmail-read-only"),
                         account_ref="gmail-test", user_id=user.user_id)
    fake = FakeGmail()
    service = UserIOService(store, None, None, gmail_outbox=fake)
    return store, service, owner, login, other, other_login, fake


class LocalServer:
    def __init__(self, service):
        self.server = ThreadingHTTPServer(("127.0.0.1", 0), handler(service, token="fixture-service"))
        self.thread = threading.Thread(target=self.server.serve_forever, daemon=True)

    def __enter__(self):
        self.thread.start()
        return self

    def __exit__(self, *_):
        self.server.shutdown()
        self.server.server_close()
        self.thread.join(3)

    def call(self, method, path, token="", body=None, *, form=False, cookie="", response_headers=False):
        headers = {"Content-Type": "application/x-www-form-urlencoded" if form else "application/json"}
        if token:
            headers["Authorization"] = "Bearer " + token
        if cookie:
            headers["Cookie"] = cookie
        data = None if body is None else (urlencode(body) if form else json.dumps(body)).encode()
        request = Request(f"http://127.0.0.1:{self.server.server_port}" + path,
                          method=method, data=data, headers=headers)
        try:
            with urlopen(request, timeout=5) as response:
                return (response.status, json.loads(response.read()), response.headers) if response_headers else (response.status, json.loads(response.read()))
        except HTTPError as response:
            return response.code, json.loads(response.read())

    def mcp(self, token, name, arguments=None):
        status, response = self.call("POST", "/mcp", token, {
            "jsonrpc": "2.0", "id": 1, "method": "tools/call",
            "params": {"name": name, "arguments": arguments or {}},
        })
        assert status == 200
        return response["result"]["structuredContent"]

    def grant(self, store, user, client):
        redirect = "https://fixture.example.invalid/callback"
        verifier = "synthetic-verifier-long-enough-0123456789"
        challenge = base64.urlsafe_b64encode(hashlib.sha256(verifier.encode()).digest()).decode().rstrip("=")
        code = store.create_oauth_code(user_id=user.user_id, client_id=client,
                                       redirect_uri=redirect, code_challenge=challenge, scope="userio")
        status, result = self.call("POST", "/token", body={
            "grant_type": "authorization_code", "client_id": client, "code": code,
            "redirect_uri": redirect, "code_verifier": verifier,
        }, form=True)
        assert status == 200
        return result

    def refresh(self, token_set, client):
        return self.call("POST", "/token", body={
            "grant_type": "refresh_token", "client_id": client,
            "refresh_token": token_set["refresh_token"],
        }, form=True)


def test_oauth_connection_policy_survives_refresh_and_isolates_grants(tmp_path):
    store, service, owner, login, other, other_login, fake = create_fixture(tmp_path)
    try:
        with LocalServer(service) as api:
            client, _ = store.register_oauth_client(redirect_uris=["https://fixture.example.invalid/callback"],
                                                    token_endpoint_auth_method="none")
            another_client, _ = store.register_oauth_client(redirect_uris=["https://fixture.example.invalid/callback"],
                                                            token_endpoint_auth_method="none")
            selected = api.grant(store, owner, client)
            same_client = api.grant(store, owner, client)
            different_client = api.grant(store, owner, another_client)
            foreign = api.grant(store, other, client)
            identity = api.mcp(selected["access_token"], "userio.connection.get")
            assert identity["ok"] and identity["client_id"] == client
            connection = identity["connection_id"]
            assert connection != api.mcp(same_client["access_token"], "userio.connection.get")["connection_id"]
            status, records = api.call("GET", "/v1/oauth-connections", login)
            assert status == 200
            assert connection in {r["connection_id"] for r in records["connections"]}
            assert "token_hash" not in json.dumps(records)
            assert "access_token" not in json.dumps(records)
            status, foreign_records = api.call("GET", "/v1/oauth-connections", other_login)
            assert status == 200 and connection not in {r["connection_id"] for r in foreign_records["connections"]}
            setting = f"/v1/oauth-connections/{connection}/hidden-chats"
            assert api.call("POST", setting, other_login, {"hidden_chats": ["hidden"]})[0] != 200
            assert api.call("POST", setting, selected["access_token"], {"hidden_chats": ["hidden"]})[0] == 403
            with store._connection:
                store._connection.execute("INSERT INTO phone_conversation_aliases VALUES (?,?,?)",
                                          (owner.user_id, "legacy-hidden-alias", "hidden"))
            status, configured = api.call("POST", setting, login, {"hidden_chats": ["legacy-hidden-alias"]})
            assert status == 200 and configured["hidden_chats"] == ["hidden"]
            def check(token):
                rows = api.mcp(token, "userio.channels.list")["chats"]
                assert {r["id"] for r in rows} == {"visible"}
                search = api.mcp(token, "userio.channels.search", {"query": "needle", "scope": "message"})
                assert {r["conversation_id"] for r in search["results"]} == {"visible"}
                assert api.mcp(token, "userio.conversation.get", {"conversation_id": "hidden"}) == {
                    "ok": False, "error": "closed for this connection"}
                assert api.mcp(token, "userio.conversation.get", {"conversation_id": "legacy-hidden-alias"}) == {
                    "ok": False, "error": "closed for this connection"}
                assert api.mcp(token, "userio.connection.get") == identity
            check(selected["access_token"])
            status, _ = api.refresh(selected, another_client)
            assert status == 400
            status, rotated = api.refresh(selected, client)
            assert status == 200
            check(rotated["access_token"])
            check(selected["access_token"])
            assert api.refresh(selected, client)[0] == 400
            prepare = {"conversation_id": "visible", "text": "synthetic reply",
                       "request_id": "oauth-visible-draft-0001"}
            assert api.mcp(rotated["access_token"], "userio.messages.prepare", {
                **prepare, "conversation_id": "hidden"}) == {"ok": False, "error": "closed for this connection"}
            draft = api.mcp(rotated["access_token"], "userio.messages.prepare", prepare)
            assert draft["ok"], draft
            hidden_draft = api.mcp(same_client["access_token"], "userio.messages.prepare", {
                **prepare, "conversation_id": "hidden", "request_id": "oauth-hidden-draft-0001"})
            assert hidden_draft["ok"], hidden_draft
            def snapshot(d):
                return {"draft_id": d["draft_id"], "confirm": True, "expected_text": d["body"],
                        "expected_chat_id": d["conversation_id"], "expected_attachments": d["expected_attachments"]}
            assert api.mcp(rotated["access_token"], "userio.messages.send", snapshot(hidden_draft)) == {
                "ok": False, "error": "closed for this connection"}
            assert api.mcp(rotated["access_token"], "userio.messages.send", {
                **snapshot(hidden_draft), "draft_id": "fixture-missing-draft"}) == {
                "ok": False, "error": "closed for this connection"}
            assert not fake.sent
            sent = api.mcp(rotated["access_token"], "userio.messages.send", snapshot(draft))
            assert sent["ok"], sent
            assert len(fake.sent) == 1 and fake.sent[0]["recipient"] == "visible@example.invalid"
            for control in (same_client, different_client, foreign):
                rows = api.mcp(control["access_token"], "userio.channels.list")["chats"]
                assert {r["id"] for r in rows} == {"visible", "hidden"}
            assert api.call("POST", setting, login, {"hidden_chats": []})[0] == 200
            assert {r["id"] for r in api.mcp(rotated["access_token"], "userio.channels.list")["chats"]} == {"visible", "hidden"}
    finally:
        store.close()


def test_hidden_chat_connection_can_prepare_and_send_to_known_visible_chat(tmp_path):
    store, service, owner, _, _, _, fake = create_fixture(tmp_path)
    try:
        credential = PersonalTokens(store).create(owner.user_id, "fixture", hidden_chats=["hidden"])
        readonly = PersonalTokens(store).create(owner.user_id, "readonly", scope="read_only",
                                                hidden_chats=["hidden"])
        with LocalServer(service) as api:
            token = credential["token"]
            assert api.mcp(token, "userio.connection.get") == {
                "ok": True, "kind": "personal", "connection_id": credential["id"]}
            arguments = {"conversation_id": "visible", "text": "synthetic reply",
                         "request_id": "visible-draft-0001"}
            assert api.mcp(token, "userio.messages.prepare", {**arguments, "conversation_id": "hidden"}) == {
                "ok": False, "error": "closed for this connection"}
            assert not api.mcp(readonly["token"], "userio.messages.prepare", arguments)["ok"]
            result = api.mcp(token, "userio.messages.prepare", arguments)
            assert result["ok"], result
            assert len(fake.sent) == 0
            send = {"draft_id": result["draft_id"], "confirm": True, "expected_text": result["body"],
                    "expected_chat_id": result["conversation_id"],
                    "expected_attachments": result["expected_attachments"]}
            sent = api.mcp(token, "userio.messages.send", send)
            assert sent["ok"], sent
            assert len(fake.sent) == 1
            assert fake.sent[0]["recipient"] == "visible@example.invalid"
            assert not api.mcp(token, "userio.messages.prepare", {
                "account_ref": "gmail-test", "identifier": "hidden@example.invalid",
                "text": "synthetic reply", "request_id": "unknown-contact-0001"})["ok"]
    finally:
        store.close()


def test_legacy_oauth_policy_migrates_unambiguous_group_and_refuses_ambiguous_edit(tmp_path):
    store, _, owner, login, other, _, _ = create_fixture(tmp_path)
    first, _ = store.register_oauth_client(redirect_uris=["https://fixture.example.invalid/callback"],
                                            token_endpoint_auth_method="none")
    second, _ = store.register_oauth_client(redirect_uris=["https://fixture.example.invalid/callback"],
                                             token_endpoint_auth_method="none")
    selected = store.issue_oauth_tokens(user_id=owner.user_id, client_id=first, scope="userio")
    same_client_foreign = store.issue_oauth_tokens(user_id=other.user_id, client_id=first, scope="userio")
    ambiguous_hidden = store.issue_oauth_tokens(user_id=owner.user_id, client_id=second, scope="userio")
    ambiguous_visible = store.issue_oauth_tokens(user_id=owner.user_id, client_id=second, scope="userio")
    path = store._path
    # Model pre-family persisted OAuth rows. This is a disposable synthetic DB.
    with store._connection:
        store._connection.execute("UPDATE api_tokens SET oauth_connection_id=NULL WHERE kind='oauth'")
        store._connection.execute("DELETE FROM oauth_connections")
        for credential in (selected, ambiguous_hidden):
            store._connection.execute("UPDATE api_tokens SET hidden_chats=? WHERE token_hash=?",
                                      (json.dumps(["hidden"]), store._token_hash(credential["access_token"])))
    store.close()
    store = SQLiteUserIOStore(path)
    try:
        service = UserIOService(store, None, None)
        with LocalServer(service) as api:
            _, listing = api.call("GET", "/v1/oauth-connections", login)
            records = {row["client_id"]: row for row in listing["connections"]}
            migrated, ambiguous = records[first], records[second]
            assert migrated["legacy"] and migrated["configurable"] and migrated["legacy_restrictions_present"]
            assert ambiguous["legacy"] and not ambiguous["configurable"] and ambiguous["legacy_restrictions_present"]
            assert migrated["hidden_chats"] == ambiguous["hidden_chats"] == []
            assert api.mcp(selected["access_token"], "userio.conversation.get", {"conversation_id": "hidden"})["error"] == "closed for this connection"
            assert api.mcp(ambiguous_hidden["access_token"], "userio.conversation.get", {"conversation_id": "hidden"})["error"] == "closed for this connection"
            assert api.mcp(ambiguous_visible["access_token"], "userio.conversation.get", {"conversation_id": "hidden"})["ok"]
            assert api.refresh(ambiguous_hidden, second)[0] == 400
            assert api.refresh(ambiguous_visible, second)[0] == 400
            # No legacy restriction escapes through the refresh, even if its own row has no list.
            assert api.refresh(selected, first)[0] == 400
            assert ambiguous["active_refresh"] == 2
            assert api.call("POST", "/v1/oauth-connections/" + ambiguous["connection_id"] + "/hidden-chats",
                            login, {"hidden_chats": ["hidden"]})[0] != 200
            assert api.call("POST", "/v1/oauth-connections/" + migrated["connection_id"] + "/hidden-chats",
                            login, {"hidden_chats": ["hidden"]})[0] == 200
            status, new = api.refresh(selected, first)
            assert status == 200
            assert api.mcp(new["access_token"], "userio.connection.get")["connection_id"] == migrated["connection_id"]
            assert api.mcp(new["access_token"], "userio.conversation.get", {"conversation_id": "hidden"})["error"] == "closed for this connection"
            assert api.mcp(same_client_foreign["access_token"], "userio.conversation.get",
                           {"conversation_id": "hidden"})["ok"]
            assert api.call("POST", "/v1/oauth-connections/" + migrated["connection_id"] + "/hidden-chats",
                            login, {"hidden_chats": []})[0] == 200
            assert api.mcp(new["access_token"], "userio.conversation.get", {"conversation_id": "hidden"})["ok"]
            with store._connection:
                store._connection.execute("UPDATE api_tokens SET revoked_at=0 WHERE token_hash IN (?,?)",
                    (store._token_hash(new["access_token"]), store._token_hash(new["refresh_token"])))
            assert api.refresh(new, first)[0] == 400
            assert api.call("GET", "/v1/conversations", new["access_token"])[0] == 401
    finally:
        store.close()


def test_hidden_connection_voice_targets_must_be_exact_visible_existing_chats(tmp_path):
    store, service, owner, _, _, _, _ = create_fixture(tmp_path)
    from types import SimpleNamespace
    try:
        for provider, ref, name, pairs in (
            ("telegram", "telegram:100", "Fixture", (("tg-visible", "101"), ("tg-hidden", "102"))),
            ("matrix", "matrix:fixture", "A human-readable name",
             (("mx-visible", "!visible:fixture.invalid"), ("mx-hidden", "!hidden:fixture.invalid"))),
        ):
            store.register_account(account_id=ref, provider=provider, display_name=name,
                                   can_read=True, can_reply=False, credential_ref="fixture", user_id=owner.user_id)
            for i, (cid, peer) in enumerate(pairs):
                store.ingest(InboxMessage(provider, f"{provider}-{i}", "fixture", "needle", 5+i,
                                         peer_id=peer, conversation_kind="direct"),
                             conversation_id=cid, policy=ConversationPolicy(provider),
                             account_ref=ref, user_id=owner.user_id, passive=True,
                             conversation_key=ref + ":" + peer)
                stored = store.conversation(cid, user_id=owner.user_id)
                assert stored and stored["account_ref"] == ref and stored["peer_id"] == peer
        started, stopped = [], []
        records = {
            "tg-hidden-call": {"call_id": "tg-hidden-call", "account_ref": "telegram:100", "target": "102"},
            "mx-hidden-call": {"call_id": "mx-hidden-call", "account_ref": "matrix:fixture",
                               "target": "@other:fixture.invalid", "room_id": "!hidden:fixture.invalid"},
        }

        def start(**args):
            started.append(args)
            call = {"call_id": "visible-call-" + str(len(started)), **args}
            records[call["call_id"]] = call
            return call

        def get(call_id, user_id):
            return records[call_id]

        def stop(call_id, user_id):
            stopped.append(call_id)
            return records[call_id]

        service._telegram_calls = service._matrix_calls = SimpleNamespace(start=start, get=get, stop=stop)
        credential = PersonalTokens(store).create(owner.user_id, "fixture", hidden_chats=["tg-hidden", "mx-hidden"])
        token = credential["token"]
        with LocalServer(service) as api:
            telegram = {"account_ref": "telegram:100", "target": "101", "purpose": "synthetic",
                        "request_id": "fixture-request-0001", "confirm": True}
            matrix = {"account_ref": "matrix:fixture", "room_id": "!visible:fixture.invalid",
                      "target": "@other:fixture.invalid", "purpose": "synthetic",
                      "request_id": "fixture-request-0002", "confirm": True}
            for channel, args, closed, unknown in (
                ("telegram", telegram, {"target": "102"}, {"target": "999"}),
                ("matrix", matrix, {"room_id": "!hidden:fixture.invalid"}, {"room_id": "!unknown:fixture.invalid"}),
            ):
                tool = f"userio.calls.{channel}."
                for invalid in (closed, unknown):
                    assert api.mcp(token, tool+"start", {**args, **invalid}) == {
                        "ok": False, "error": "closed for this connection"}
                denied_id = "tg-hidden-call" if channel == "telegram" else "mx-hidden-call"
                for op in ("get", "stop"):
                    assert api.mcp(token, tool+op, {"call_id": denied_id}) == {
                        "ok": False, "error": "closed for this connection"}
                    assert api.mcp(token, tool+op, {"call_id": "missing-call"}) == {
                        "ok": False, "error": "closed for this connection"}
                receipt = api.mcp(token, tool+"start", args)
                assert receipt["ok"], receipt
                assert api.mcp(token, tool+"get", {"call_id": receipt["call"]["call_id"]})["ok"]
                assert api.mcp(token, tool+"stop", {"call_id": receipt["call"]["call_id"]})["ok"]
            assert len(started) == len(stopped) == 2
            assert started[1]["require_direct_room"] is True
    finally:
        store.close()


def test_hidden_connection_ordinary_messenger_reply_keeps_exact_action_binding(tmp_path):
    store = SQLiteUserIOStore(tmp_path / "messenger.sqlite")
    from test_messenger import Provider
    try:
        class ObservedProvider(Provider):
            checks = 0

            @property
            def operations(self):
                self.checks += 1
                return Provider.operations

        provider = ObservedProvider()
        service = UserIOService(store, object(), object())
        service.messenger_providers = {provider.account_ref: provider}
        store.register_account(account_id=provider.account_ref, provider="telegram",
                               display_name="Synthetic", can_read=True, can_reply=True,
                               credential_ref="relay:fixture")
        chats = {}
        for peer, label in (("-10042", "visible"), ("-10043", "hidden")):
            cid, _ = service.receive(InboxMessage("telegram", peer+":77", "fixture", "needle", 10,
                    peer_id=peer, conversation_kind="group",
                    attachments=({"kind": "telegram_routing", "provider_ref": json.dumps({"author_id": "42"})},)),
                route_id="telegram", account_ref=provider.account_ref)
            chats[label] = (cid, provider.account_ref+"|"+peer+":77")
        uid = store.default_user_id
        hidden = PersonalTokens(store).create(uid, "fixture", hidden_chats=[chats["hidden"][0]])
        control = PersonalTokens(store).create(uid, "control")
        with LocalServer(service) as api:
            def propose(token, label):
                cid, mid = chats[label]
                return api.mcp(token, "userio.messenger.propose", {
                    "account_ref": provider.account_ref, "conversation_id": cid,
                    "source_message_id": mid, "action": "reply", "payload": {"text": "synthetic reply"},
                    "request_id": "fixture-action-" + label,
                })
            checks = provider.checks
            assert propose(hidden["token"], "hidden") == {"ok": False, "error": "closed for this connection"}
            chats["missing"] = ("missing-chat", "missing-message")
            assert propose(hidden["token"], "missing") == {"ok": False, "error": "closed for this connection"}
            chats["wrong-account"] = ("visible-nonmatching-account", "missing-message")
            store.ingest(InboxMessage("telegram", "wrong:1", "fixture", "needle", 5, peer_id="wrong"),
                         policy=ConversationPolicy("telegram"), conversation_id=chats["wrong-account"][0],
                         account_ref="foreign-account", user_id=uid, conversation_key="wrong-account", passive=True)
            assert propose(hidden["token"], "wrong-account") == {"ok": False, "error": "closed for this connection"}
            assert provider.checks == checks
            other_action = propose(control["token"], "hidden")["action"]
            approve = {"action_id": other_action["id"], "expected_hash": other_action["hash"], "confirm": True}
            assert api.mcp(hidden["token"], "userio.messenger.approve", approve) == {
                "ok": False, "error": "closed for this connection"}
            assert api.mcp(hidden["token"], "userio.messenger.get", {"action_id": other_action["id"]}) == {
                "ok": False, "error": "closed for this connection"}
            assert provider.calls == []
            result = propose(hidden["token"], "visible")
            assert result["ok"], result
            approved = api.mcp(hidden["token"], "userio.messenger.approve", {
                "action_id": result["action"]["id"], "expected_hash": result["action"]["hash"], "confirm": True})
            assert approved["ok"], approved
            assert len(provider.calls) == 1 and provider.calls[0]["conversation_id"] == chats["visible"][0]
    finally:
        store.close()


def test_oauth_bridge_and_management_do_not_escape_later_hidden_policy(tmp_path):
    store, service, owner, login, other, other_login, _ = create_fixture(tmp_path)
    try:
        with LocalServer(service) as api:
            client, _ = store.register_oauth_client(redirect_uris=["https://fixture.example.invalid/callback"],
                                                    token_endpoint_auth_method="none")
            selected = api.grant(store, owner, client)
            control = api.grant(store, owner, client)
            foreign = api.grant(store, other, client)
            token = selected["access_token"]
            conn = api.mcp(token, "userio.connection.get")["connection_id"]
            verifier = "synthetic-browser-verifier-abcdefghijklmnopqrstuvwxyz"
            challenge = base64.urlsafe_b64encode(hashlib.sha256(verifier.encode()).digest()).decode().rstrip("=")
            issue = {"audience": "https://userio.dmo.airlockrun.ru", "code_challenge": challenge}
            def ticket(t):
                result = api.mcp(t, "userio.web_session.issue", issue)
                assert result["ok"], result
                return result["ticket"]
            def redeem(t):
                status, _, headers = api.call("POST", "/auth/bridge/redeem", body={
                    "ticket": t, "audience": issue["audience"], "code_verifier": verifier,
                }, response_headers=True)
                assert status == 200
                return headers["Set-Cookie"].split(";", 1)[0]
            direct = api.call("POST", "/v1/personal-tokens", login, {"name": "owner-created"})
            assert direct[0] == 201
            assert api.call("POST", "/v1/personal-tokens", token, {"name": "escape"})[0] == 403
            assert api.call("POST", "/v1/personal-tokens", direct[1]["token"], {"name": "escape"})[0] == 403
            assert api.call("POST", "/v1/users", token, {"username": "denied", "password": "synthetic-password"})[0] == 403
            assert api.mcp(token, "userio.users.create", {"username": "denied", "password": "synthetic-password"}) == {
                "ok": False, "error": "personal_login_required"}
            assert api.call("POST", "/v1/webhooks/incoming", token, {})[0] == 403
            assert api.mcp(token, "userio.profile_share.create", {
                "grantee_id": other.user_id, "account_ref": "telegram:fixture",
                "folder_id": 2, "peers": ["synthetic-peer"],
            }) == {"ok": False, "error": "personal_login_required"}
            assert api.call("POST", "/v1/personal-tokens/" + direct[1]["id"] + "/hidden-chats",
                            token, {"hidden_chats": []})[0] == 403
            before, pending = redeem(ticket(token)), ticket(token)
            old_ticket = store.issue_web_session_ticket(user_id=owner.user_id, audience=issue["audience"],
                                                        code_challenge=challenge)
            assert api.call("POST", "/auth/bridge/redeem", body={
                "ticket": old_ticket, "audience": issue["audience"], "code_verifier": verifier})[0] == 401
            unrelated = [redeem(ticket(control["access_token"])), redeem(ticket(foreign["access_token"]))]
            assert api.call("POST", "/v1/personal-tokens", cookie=before, body={"name": "escape"})[0] == 403
            assert api.call("GET", "/v1/oauth-connections", cookie=before)[0] == 403
            assert api.call("GET", "/v1/personal-tokens", cookie=before)[0] == 403
            assert api.call("POST", "/authorize", cookie=before, form=True, body={
                "response_type": "code", "client_id": client,
                "redirect_uri": "https://fixture.example.invalid/callback",
                "code_challenge": challenge, "code_challenge_method": "S256",
                "consent": "allow", "scope": "userio",
            })[0] == 401
            setting = f"/v1/oauth-connections/{conn}/hidden-chats"
            assert api.call("POST", setting, login, {"hidden_chats": ["hidden"]})[0] == 200
            assert api.call("POST", setting, cookie=before, body={"hidden_chats": []})[0] == 403
            assert api.call("GET", "/v1/conversations/hidden", cookie=before)[0] == 403
            status, listing = api.call("GET", "/v1/conversations", cookie=before)
            assert status == 200 and {chat["id"] for chat in listing["conversations"]} == {"visible"}
            status, search = api.call("GET", "/v1/search?q=needle&scope=message&mode=text", cookie=before)
            assert status == 200 and {r["conversation_id"] for r in search["results"]} == {"visible"}
            # A ticket issued before the restriction cannot bootstrap a new full session.
            assert api.call("POST", "/auth/bridge/redeem", body={
                "ticket": pending, "audience": issue["audience"], "code_verifier": verifier})[0] != 200
            assert api.refresh(selected, client)[0] == 200
            # A rotation is the same family. Expire the original access row
            # synthetically; the existing browser cookie uses current family state.
            with store._connection:
                store._connection.execute("UPDATE api_tokens SET expires_at=0 WHERE oauth_connection_id=? AND token_type='access'",
                                          (conn,))
            assert api.call("GET", "/v1/conversations/hidden", cookie=before)[0] == 403
            assert api.call("GET", "/v1/conversations", token)[0] == 401
            for cookie in unrelated:
                assert api.call("GET", "/v1/conversations/hidden", cookie=cookie)[0] == 200
            assert api.call("POST", setting, login, {"hidden_chats": []})[0] == 200
            assert api.call("GET", "/v1/conversations/hidden", cookie=before)[0] == 200
            assert api.call("POST", "/auth/bridge/redeem", body={
                "ticket": pending, "audience": issue["audience"], "code_verifier": verifier})[0] == 401
            # The entire family revoked: the previously issued cookie is invalid.
            with store._connection:
                store._connection.execute("UPDATE api_tokens SET revoked_at=0 WHERE oauth_connection_id=?", (conn,))
            assert api.call("GET", "/v1/conversations/hidden", cookie=before)[0] != 200
    finally:
        store.close()


def test_initialized_oauth_schema_is_read_only_while_another_writer_is_active(tmp_path):
    import sqlite3
    from universal_userio.oauth_connections import ensure_schema
    path = tmp_path / "ready.sqlite"
    store = SQLiteUserIOStore(path)
    writer = sqlite3.connect(path, timeout=0.1)
    reader = sqlite3.connect(path, timeout=0.1)
    reader.row_factory = sqlite3.Row
    try:
        writer.execute("BEGIN IMMEDIATE")
        ensure_schema(reader)
        assert not reader.in_transaction
    finally:
        writer.rollback()
        writer.close()
        reader.close()
        store.close()
