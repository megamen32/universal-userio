CREATE TABLE IF NOT EXISTS main.auto_reply_rules (
    user_id TEXT NOT NULL, id TEXT NOT NULL,
    conversation_id TEXT NOT NULL, match_type TEXT NOT NULL,
    pattern TEXT NOT NULL, flags TEXT NOT NULL, reply_text TEXT NOT NULL,
    enabled INTEGER NOT NULL DEFAULT 0,
    chatgpt_opt_in INTEGER NOT NULL DEFAULT 0,
    position INTEGER NOT NULL,
    created_at REAL NOT NULL, updated_at REAL NOT NULL,
    PRIMARY KEY (user_id, id)
);
CREATE INDEX IF NOT EXISTS main.idx_auto_reply_rule_order
ON auto_reply_rules (user_id, conversation_id, position);
CREATE TABLE IF NOT EXISTS main.auto_reply_deliveries (
    user_id TEXT NOT NULL, source TEXT NOT NULL,
    account_ref TEXT NOT NULL, message_id TEXT NOT NULL,
    conversation_id TEXT NOT NULL, rule_id TEXT NOT NULL,
    request_id TEXT NOT NULL, draft_id TEXT NOT NULL DEFAULT '',
    state TEXT NOT NULL, created_at REAL NOT NULL,
    updated_at REAL NOT NULL,
    PRIMARY KEY (user_id, source, account_ref, message_id)
);
