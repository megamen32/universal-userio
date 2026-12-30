CREATE TABLE provider_accounts (
    user_id TEXT NOT NULL,id TEXT NOT NULL,provider TEXT NOT NULL,display_name TEXT NOT NULL,
    can_read INTEGER NOT NULL,can_reply INTEGER NOT NULL,credential_ref TEXT NOT NULL,enabled INTEGER NOT NULL,
    PRIMARY KEY(user_id,id)
);
CREATE TABLE conversations (
    user_id TEXT NOT NULL,id TEXT NOT NULL,account_ref TEXT NOT NULL,PRIMARY KEY(user_id,id)
);
CREATE TABLE messages (
    user_id TEXT NOT NULL,conversation_id TEXT NOT NULL,source TEXT NOT NULL,received_at REAL NOT NULL,deleted_at REAL
);
INSERT INTO provider_accounts VALUES
    ('fixture-a','gmail-alias','gmail','Fixture mail',1,1,'himalaya:alias',1),
    ('fixture-a','sms:fixture','sms','Fixture device',1,1,'sms-native:default',1),
    ('fixture-a','telegram:a','telegram','Telegram A',1,1,'telegram-qr:account-fixture',1),
    ('fixture-a','telegram:b','telegram','Telegram B',1,0,'fixture-ref',0),
    ('fixture-b','telegram:a','telegram','Foreign',1,1,'fixture-ref',1);
INSERT INTO conversations VALUES
    ('fixture-a','mail-a','gmail-alias'),('fixture-a','mail-b','other-mail'),
    ('fixture-a','sms-a','sms:fixture'),('fixture-a','tg-a','telegram:a'),
    ('fixture-a','tg-b','telegram:b'),('fixture-b','tg-a','telegram:a');
INSERT INTO messages VALUES
    ('fixture-a','mail-a','gmail:alias',12,NULL),('fixture-a','mail-b','gmail:alias',19,NULL),
    ('fixture-a','tg-a','telegram',10,NULL),('fixture-a','tg-a','telegram',15,16),
    ('fixture-a','tg-b','telegram',30,NULL),('fixture-b','tg-a','telegram',999,NULL);
