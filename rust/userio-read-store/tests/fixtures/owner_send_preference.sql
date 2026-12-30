CREATE TABLE user_preferences (
    user_id TEXT NOT NULL, key TEXT NOT NULL, value TEXT NOT NULL,
    updated_at REAL NOT NULL, PRIMARY KEY(user_id,key)
);
INSERT INTO user_preferences VALUES
    ('fixture-fallback-no','send_enabled','  NO  ',0),
    ('fixture-precedence-on','send_enabled','0',0),
    ('fixture-precedence-on','capability:send','1',0),
    ('fixture-precedence-off','send_enabled','1',0),
    ('fixture-precedence-off','capability:send',char(28)||' FaLsE '||char(31),0),
    ('fixture-explicit-empty','send_enabled','0',0),
    ('fixture-explicit-empty','capability:send','',0),
    ('fixture-primary-zero','send_enabled','1',0),
    ('fixture-primary-zero','capability:send','0',0),
    ('fixture-primary-off','capability:send','Off',0),
    ('fixture-unrelated','capability:read','0',0),
    ('fixture-fallback-false','send_enabled','false',0);
