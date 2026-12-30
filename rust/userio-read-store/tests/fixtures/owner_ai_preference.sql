CREATE TABLE user_preferences (
    user_id TEXT NOT NULL,
    key TEXT NOT NULL,
    value TEXT NOT NULL,
    updated_at REAL NOT NULL,
    PRIMARY KEY(user_id,key)
);
INSERT INTO user_preferences VALUES
    ('fixture-a', 'automatic_ai_paused', '1', 0),
    ('fixture-b', 'automatic_ai_paused', '0', 0),
    ('fixture-c', 'auto_read', '1', 0),
    ('fixture-d', 'automatic_ai_paused', 'true', 0),
    ('fixture-e', 'automatic_ai_paused', '01', 0),
    ('fixture-f', 'automatic_ai_paused', ' 1 ', 0),
    ('fixture-g', 'automatic_ai_paused', '', 0);
