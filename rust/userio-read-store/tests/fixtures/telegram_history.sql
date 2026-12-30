CREATE TABLE phone_conversation_aliases (
    user_id TEXT NOT NULL,old_id TEXT NOT NULL,canonical_id TEXT NOT NULL,
    PRIMARY KEY(user_id,old_id)
);
CREATE TABLE conversations (
    user_id TEXT NOT NULL,id TEXT NOT NULL,source TEXT NOT NULL,account_ref TEXT NOT NULL,
    PRIMARY KEY(user_id,id)
);
CREATE TABLE messages (
    user_id TEXT NOT NULL,source TEXT NOT NULL,message_id TEXT NOT NULL,
    conversation_id TEXT NOT NULL,sender TEXT NOT NULL,body TEXT NOT NULL,
    direction TEXT NOT NULL,received_at REAL NOT NULL,seen_at REAL,edited_at REAL,
    provider_read INTEGER,deleted_at REAL,
    PRIMARY KEY(user_id,source,message_id)
);
CREATE TABLE message_attachments (
    user_id TEXT NOT NULL,source TEXT NOT NULL,message_id TEXT NOT NULL,
    idx INTEGER NOT NULL,kind TEXT NOT NULL,content_type TEXT NOT NULL,
    filename TEXT NOT NULL,size INTEGER,src TEXT,attachment_id TEXT,provider_ref TEXT,
    transcript TEXT,transcription_status TEXT,transcription_model TEXT,provider_media_id TEXT,
    PRIMARY KEY(user_id,source,message_id,idx)
);
INSERT INTO conversations VALUES
    ('owner-a','chat-a','telegram','telegram:fixture-a'),
    ('owner-a','chat-b','telegram','telegram:fixture-b'),
    ('owner-a','sms-chat','sms','sms:fixture'),
    ('owner-a','legacy-blank','telegram',''),
    ('owner-b','chat-a','telegram','telegram:fixture-a');
INSERT INTO phone_conversation_aliases VALUES
    ('owner-a','alias-a','chat-a'),
    ('owner-b','alias-a','chat-a');
INSERT INTO messages VALUES
    ('owner-a','telegram','msg-2','chat-a','A','old','incoming',40,NULL,NULL,NULL,NULL),
    ('owner-a','telegram','msg-9','chat-a','A','nine','incoming',30,31,32,1,NULL),
    ('owner-a','telegram','msg-10','chat-a','A','ten','outgoing',20,NULL,NULL,0,NULL),
    ('owner-a','telegram','msg-11','chat-a','A','deleted','incoming',10,NULL,NULL,NULL,12),
    ('owner-a','telegram','msg-12','chat-a','A','boundary','incoming',5,NULL,NULL,NULL,NULL),
    ('owner-a','telegram','no-provider-id','chat-a','A','not a cursor row','incoming',50,NULL,NULL,NULL,NULL),
    ('owner-a','telegram','msg-8','chat-b','B','other account','incoming',60,NULL,NULL,NULL,NULL),
    ('owner-a','telegram','msg-6','legacy-blank','A','legacy no account','incoming',55,NULL,NULL,NULL,NULL),
    ('owner-b','telegram','msg-10','chat-a','B','other owner','incoming',70,NULL,NULL,NULL,NULL);
INSERT INTO message_attachments VALUES
    ('owner-a','telegram','msg-9',2,'file','text/plain','second.txt',20,NULL,NULL,NULL,NULL,NULL,NULL,NULL),
    ('owner-a','telegram','msg-9',0,'file','text/plain','first.txt',10,NULL,'local-media','ref','fixture text','complete','fixture','provider-media'),
    ('owner-b','telegram','msg-10',0,'file','text/plain','other-owner.txt',30,NULL,NULL,NULL,NULL,NULL,NULL,NULL),
    ('owner-a','sms','msg-10',0,'file','text/plain','other-source.txt',40,NULL,NULL,NULL,NULL,NULL,NULL,NULL);
