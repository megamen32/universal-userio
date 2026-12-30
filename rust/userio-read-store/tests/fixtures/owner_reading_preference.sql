CREATE TABLE user_preferences (
    user_id TEXT NOT NULL,
    key TEXT NOT NULL,
    value TEXT NOT NULL,
    updated_at REAL NOT NULL,
    PRIMARY KEY(user_id,key)
);
INSERT INTO user_preferences VALUES
    ('fixture-a', 'auto_read', 'false', 0),
    ('fixture-b', 'auto_read', 'true', 0),
    ('fixture-c', 'unrelated', 'false', 0),
    ('fixture-d', 'auto_read', 'TRUE', 0),
    ('fixture-e', 'auto_read', '', 0),
    ('fixture-f', 'auto_read', ' true ', 0);
