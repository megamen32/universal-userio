"""Public MCP forum topics -> registered Rust owner -> synthetic MTProto.

Loopback, a disposable SQLite store and canned replies only: no real group,
credential or Telegram topic is involved.
"""
import dataclasses
import os
from pathlib import Path
import subprocess
import tempfile
from contextlib import closing, contextmanager

from universal_userio.connector_contract import ConnectorRegistry, HttpConnector
from universal_userio.contracts import InboxMessage
from universal_userio.mcp_surface import UserIOMcpSurface
from universal_userio.service import UserIOService
from universal_userio.store import SQLiteUserIOStore

ACCOUNT = "telegram:123"
CREATE_TOPIC = "2f98c3d5"


@contextmanager
def connector_process(root, store):
    env = dict(os.environ, USERIO_CONNECTOR_DB=str(root / "store.sqlite"),
               USERIO_CONNECTOR_USER=store.owner().user_id, USERIO_CONNECTOR_ACCOUNT=ACCOUNT,
               USERIO_CONNECTOR_TOKEN_FILE=str(root / "token"), USERIO_CONNECTOR_ADDR="127.0.0.1:0",
               USERIO_TEST_FORUM_TOPICS="1", USERIO_TEST_INVOCATIONS=str(root / "invocations"))
    with subprocess.Popen([os.environ["TELEGRAM_VERIFIED_FIXTURE_BINARY"]], stdout=subprocess.PIPE,
                          stderr=subprocess.PIPE, text=True, env=env) as process:
        try:
            address = process.stdout.readline().strip()
            assert address, process.stderr.read()
            yield HttpConnector("http://" + address, token=(root / "token").read_text())
        finally:
            process.terminate()
            try:
                process.wait(timeout=5)
            except subprocess.TimeoutExpired:
                process.kill()
                process.wait()


def offline_test(root):
    with closing(SQLiteUserIOStore(root / "store.sqlite")) as store:
        store.register_account(account_id=ACCOUNT, provider="telegram", display_name="Fixture owner",
                               can_read=True, can_reply=True, credential_ref="unused")
        service = UserIOService(store, None, None)
        surface = UserIOMcpSurface(store, service)
        owner = store.owner()

        def chat(peer):
            conversation, _ = service.receive(
                InboxMessage("telegram", f"{peer}:1", "5", "hello", 1, conversation_kind="group", peer_id=peer),
                route_id="telegram", account_ref=ACCOUNT)
            return conversation

        forum, plain, member, direct = (chat("-1000000000042"), chat("-1000000000043"),
                                        chat("-1000000000044"), chat("99"))

        def call(name, args, principal=owner):
            return surface.dispatch("userio.messenger.forum_topics." + name, args, principal=principal)

        def creates():
            path = root / "invocations"
            return path.read_text().splitlines().count(CREATE_TOPIC) if path.exists() else 0

        names = {tool["name"] for tool in surface.tool_manifest(principal=owner)["tools"]}
        assert {"userio.messenger.forum_topics.list", "userio.messenger.forum_topics.create"} <= names

        with connector_process(root, store) as connector:
            service.connector_registry = ConnectorRegistry({(owner.user_id, ACCOUNT): [connector]})

            # Bounded pagination: follow next_offset until it is null.
            first = call("list", {"account_ref": ACCOUNT, "conversation_id": forum, "limit": 2})
            assert first["ok"], first
            assert [row["title"] for row in first["topics"]] == ["  Exact topic  ", "Second"]
            assert first["topics"][0]["thread_id"] == "19" and first["can_create_topic"] is True
            assert first["total_count"] == 3
            assert first["next_offset"] == {"offset_date": 1700, "offset_id": 9, "offset_topic": 7}
            second = call("list", {"account_ref": ACCOUNT, "conversation_id": forum, "limit": 2,
                                   "offset": first["next_offset"]})
            assert [row["topic_id"] for row in second["topics"]] == ["1"], second
            last = call("list", {"account_ref": ACCOUNT, "conversation_id": forum, "limit": 2,
                                 "offset": second["next_offset"]})
            assert last["topics"] == [] and last["next_offset"] is None, last
            for bad in ({"limit": 101}, {"limit": 0}, {"offset": {"offset_id": -1}},
                        {"offset": {"account_id": "x"}}):
                refused = call("list", {"account_ref": ACCOUNT, "conversation_id": forum, **bad})
                assert not refused["ok"], refused

            # Identity: an ordinary supergroup and a private chat are refused.
            refused = call("list", {"account_ref": ACCOUNT, "conversation_id": plain})
            assert refused["error"] == "forum_supergroup_required" and "forum" in refused["message"], refused
            refused = call("list", {"account_ref": ACCOUNT, "conversation_id": direct})
            assert refused["error"] == "forum_supergroup_conversation_required", refused
            refused = call("list", {"account_ref": "telegram:456", "conversation_id": forum})
            assert not refused["ok"], refused

            # Another user has no access to this account: both tools refuse, nothing reaches Telegram.
            stranger = dataclasses.replace(owner, user_id="stranger", username="stranger")
            refused = call("list", {"account_ref": ACCOUNT, "conversation_id": forum}, stranger)
            assert refused["ok"] is False and refused["error"] == "forum_topics_provider_not_supported", refused
            refused = call("create", {"account_ref": ACCOUNT, "conversation_id": forum,
                                      "title": "Stranger topic", "request_id": "fixture-topic-stranger"}, stranger)
            assert refused["ok"] is False and refused["error"] == "account_not_found", refused
            assert creates() == 0

            # A plain member may list but is refused creation before any mutation.
            listed = call("list", {"account_ref": ACCOUNT, "conversation_id": member})
            assert listed["ok"] and listed["can_create_topic"] is False, listed
            refused = call("create", {"account_ref": ACCOUNT, "conversation_id": member,
                                      "title": "Fixture topic", "request_id": "fixture-topic-member"})
            assert refused["ok"] is False and refused["error"] == "forum_manage_topics_required", refused
            assert "manage topics" in refused["message"], refused
            assert creates() == 0

            # UserIO credential checks come before the connector.
            read_only = dataclasses.replace(owner, read_only=True)
            refused = call("create", {"account_ref": ACCOUNT, "conversation_id": forum,
                                      "title": "Fixture topic", "request_id": "fixture-topic-readonly"}, read_only)
            assert refused["error"] == "read_only_token", refused
            assert call("list", {"account_ref": ACCOUNT, "conversation_id": forum}, read_only)["ok"]
            scoped = dataclasses.replace(owner, messenger_grants=(
                {"account_ref": ACCOUNT, "access": "read_write", "chats": None, "telegram_admin": False},))
            refused = call("create", {"account_ref": ACCOUNT, "conversation_id": forum,
                                      "title": "Fixture topic", "request_id": "fixture-topic-scoped"}, scoped)
            assert refused["error"] == "telegram_admin_permission_required", refused
            assert creates() == 0

            # Creation with provider readback, replay without a second mutation.
            args = {"account_ref": ACCOUNT, "conversation_id": forum, "title": "Fixture topic",
                    "request_id": "fixture-topic-create-01"}
            created = call("create", args)
            assert created["ok"] and created["status"] == "complete", created
            assert created["topic"]["topic_id"] == created["topic"]["thread_id"] == "31"
            assert created["topic"]["title"] == "Fixture topic" and created["verified"] is True
            assert call("create", args) == created and creates() == 1
            conflict = call("create", {**args, "title": "Other title"})
            assert conflict["ok"] is False and conflict["error"] == "idempotency_conflict", conflict
            for title in ("", " ", "x" * 129, "Ж" * 65, "bad\nname"):
                assert not call("create", {**args, "title": title, "request_id": "fixture-topic-bad"})["ok"]
            assert creates() == 1

            lost = {**args, "title": "Fixture lost", "request_id": "fixture-topic-lost-01"}
            unknown = call("create", lost)
            assert unknown["ok"] and unknown["status"] == "unknown", unknown
            assert creates() == 2

        with connector_process(root, store) as connector:
            service.connector_registry = ConnectorRegistry({(owner.user_id, ACCOUNT): [connector]})
            # The durable connector journal survives restart: no replay of UNKNOWN.
            assert call("create", lost)["status"] == "unknown"
            assert call("create", args) == created
            assert creates() == 2


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as directory:
        root = Path(directory)
        (root / "token").write_text("fixture-token")
        offline_test(root)
    print("PASS: MCP forum topic listing with bounded pagination, identity and rights refusals, verified creation")
