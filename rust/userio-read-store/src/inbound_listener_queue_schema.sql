CREATE TABLE IF NOT EXISTS main.post_ingress_listener_queue (
    user_id TEXT NOT NULL, source TEXT NOT NULL,
    account_ref TEXT NOT NULL, message_id TEXT NOT NULL,
    conversation_id TEXT NOT NULL, created_at REAL NOT NULL,
    auto_reply_done_at REAL,
    PRIMARY KEY (user_id,source,account_ref,message_id)
)
