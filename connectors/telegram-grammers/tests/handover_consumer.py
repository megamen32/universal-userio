"""External, offline read-through-adapter handover and rollback regression."""
import json
import os
import subprocess
import tempfile
import sqlite3
from pathlib import Path

from universal_userio.connector_contract import ConnectorRegistry, HttpConnector


def main():
    with tempfile.TemporaryDirectory(prefix="handover-") as directory:
        (Path(directory) / "token").write_text("synthetic")
        for owner in ("old", "candidate", "bad"):
            with sqlite3.connect(Path(directory) / f"{owner}.sqlite") as db:
                db.executescript("""
                    CREATE TABLE provider_accounts(user_id TEXT,id TEXT,provider TEXT,can_read INTEGER,enabled INTEGER);
                    CREATE TABLE conversations(user_id TEXT,id TEXT,account_ref TEXT,source TEXT);
                    CREATE TABLE messages(user_id TEXT,source TEXT,message_id TEXT,conversation_id TEXT,sender TEXT,body TEXT,direction TEXT,received_at TEXT,seen_at TEXT,edited_at TEXT,provider_read INTEGER,provider_reply_to TEXT,provider_thread_id TEXT,deleted_at TEXT);
                    CREATE TABLE message_attachments(user_id TEXT,source TEXT,message_id TEXT,idx INTEGER,kind TEXT,content_type TEXT,filename TEXT,size INTEGER,src TEXT,attachment_id TEXT,provider_ref TEXT,transcript TEXT,transcription_status TEXT,transcription_model TEXT);
                    INSERT INTO provider_accounts VALUES('synthetic','telegram:123','telegram',1,1);
                    INSERT INTO conversations VALUES('synthetic','room','telegram:123','telegram');
                """)
                db.execute("INSERT INTO messages(user_id,source,message_id,conversation_id,body) VALUES(?,?,?,?,?)", ("synthetic", "telegram", "fixture", "room", owner))
                if owner == "bad":
                    db.execute("UPDATE provider_accounts SET can_read=0")
        process = subprocess.Popen(
            [os.environ["USERIO_HANDOVER_FIXTURE"], directory],
            stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True,
        )
        try:
            info = json.loads(process.stdout.readline())
            registry = ConnectorRegistry({("synthetic", "telegram:123"): [
                HttpConnector(info["url"], token="synthetic")
            ]})

            def read():
                return registry.execute("synthetic", "telegram:123", "channels.read", {"message_id": "fixture"})["message"]["body"]

            def transition(command):
                process.stdin.write(command + "\n")
                process.stdin.flush()
                return json.loads(process.stdout.readline())

            assert read() == "old"
            result = transition("read-failure")
            try:
                actual = read()
            except Exception as error:
                actual = type(error).__name__ + ":" + str(error)
            print("candidate scoped-read failure:", result["outcome"], "external read:", actual, flush=True)
            assert result["outcome"] == "rolled-back" and actual == "old"
            assert transition("contended")["outcome"] == "incumbent-retained"
            assert read() == "old"
            assert transition("success")["outcome"] == "candidate"
            assert read() == "candidate"
            assert transition("restore-old")["outcome"] == "old"
            assert read() == "old"
            result = transition("fail-candidate")
            try:
                actual = read()
            except Exception as error:
                actual = type(error).__name__ + ":" + str(error)
            print("candidate failure:", result["outcome"], "external read:", actual, flush=True)
            assert result["outcome"] == "rolled-back" and actual == "old"
            assert transition("contended")["outcome"] == "incumbent-retained"
            assert read() == "old"
            assert transition("evidence") == {"orderly_releases": 4}
            print("adapter reads: old -> candidate -> old -> old; contention retained old")
        finally:
            process.stdin.close()
            process.wait(timeout=10)


if __name__ == "__main__":
    main()
