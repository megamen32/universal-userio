"""Synthetic, repeatable local benchmark fixture. Never use a production DB."""
from pathlib import Path
import sys
import time

from universal_userio.contracts import InboxMessage
from universal_userio.service import UserIOService
from universal_userio.store import SQLiteUserIOStore
from read_bench_fixture import complete_db_fixture


def build(path):
    if path.exists():
        raise FileExistsError(path)
    store = SQLiteUserIOStore(path)
    service = UserIOService(store, object(), object())
    with store._connection:
        store._connection.execute(
            "INSERT INTO provider_accounts(user_id,id,provider,display_name,can_read,can_reply,credential_ref,enabled) VALUES(?,?,?,?,?,?,?,?)",
            (store._user(None), "sms", "sms", "Synthetic SMS", 1, 1, "synthetic", 1),
        )
    sources = ["sms", "telegram", "whatsapp", "max", "matrix", "chatgpt", "gmail:bench"]
    chats = []
    for index in range(2000):
        source = sources[index % len(sources)]
        # The fixture owns no real account or provider transport.
        chat, _ = service.receive(
            InboxMessage(source, f"seed-{index}", f"peer-{index}", f"contact-{index}", index + 1.), route_id=source
        )
        row = dict(store._connection.execute(
            "SELECT * FROM messages WHERE conversation_id=? LIMIT 1", (chat,)
        ).fetchone())
        chats.append((chat, source, row))
    columns = list(chats[0][2])
    sql = f"INSERT INTO messages ({','.join(columns)}) VALUES ({','.join('?' for _ in columns)})"
    buffer = []
    number = 0
    for index, (chat, source, row) in enumerate(chats):
        count = 39999 if index == 0 else (92 if index <= 1092 else 91)
        for _ in range(count):
            number += 1
            item = dict(row, message_id=f"bench-{number}", received_at=number+3000.,
                        body=f"synthetic message {number} common",
                        seen_at=None if number % 3 else 1.0)
            buffer.append(tuple(item[c] for c in columns))
            if len(buffer) == 2000:
                with store._connection:
                    store._connection.executemany(sql, buffer)
                buffer.clear()
    with store._connection:
        store._connection.executemany(sql, buffer)
    with store._connection:
        rows=store._connection.execute("SELECT user_id,source,message_id FROM messages WHERE message_id LIKE 'bench-%' LIMIT 20000").fetchall()
        store._connection.executemany(
            "INSERT INTO message_attachments(user_id,source,message_id,idx,kind,content_type,filename) VALUES(?,?,?,0,'document','text/plain','synthetic.txt')",
            rows,
        )
        store._connection.executemany(
            "INSERT INTO attachment_search_text(user_id,source,message_id,idx,text) VALUES(?,?,?,0,'synthetic attachment searchable')",
            rows,
        )
    complete_db_fixture(store, service)
    print("counts", store._connection.execute("SELECT count(*) FROM conversations").fetchone()[0],
          store._connection.execute("SELECT count(*) FROM messages").fetchone()[0], flush=True)
    store.close()


if __name__ == "__main__":
    build(Path(sys.argv[1]))
