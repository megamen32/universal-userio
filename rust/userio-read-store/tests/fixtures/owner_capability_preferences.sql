CREATE TABLE user_preferences (
    user_id TEXT NOT NULL, key TEXT NOT NULL, value TEXT NOT NULL,
    updated_at REAL NOT NULL, PRIMARY KEY(user_id,key)
);
INSERT INTO user_preferences VALUES
    ('fixture-all-off','capability:read','  false  ',0),
    ('fixture-all-off','capability:subscribe','NO',0),
    ('fixture-all-off','capability:download',char(28)||'Off'||char(31),0),
    ('fixture-all-off','send_enabled','0',0),
    ('fixture-primary','capability:read','TRUE',0),
    ('fixture-primary','capability:subscribe','off',0),
    ('fixture-primary','capability:download','',0),
    ('fixture-primary','capability:send','1',0),
    ('fixture-primary','send_enabled','no',0),
    ('fixture-fallback','send_enabled','FALSE',0),
    ('fixture-empty','capability:send','',0),
    ('fixture-empty','send_enabled','0',0),
    ('fixture-primary-off','capability:send',' off ',0),
    ('fixture-primary-off','send_enabled','1',0),
    ('fixture-unrelated','capability:read','0',0),
    ('fixture-unrelated','capability:unknown','false',0),
    ('fixture-unrelated','unrelated','0',0);
