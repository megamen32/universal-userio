ALTER TABLE messages ADD COLUMN source TEXT;
UPDATE messages SET source=(SELECT c.source FROM conversations c WHERE c.user_id=messages.user_id AND c.id=messages.conversation_id);
CREATE TABLE message_attachments(user_id TEXT NOT NULL,source TEXT NOT NULL,message_id TEXT NOT NULL,idx INTEGER NOT NULL,PRIMARY KEY(user_id,source,message_id,idx));
CREATE TABLE attachment_search_text(user_id TEXT NOT NULL,source TEXT NOT NULL,message_id TEXT NOT NULL,idx INTEGER NOT NULL,text TEXT NOT NULL,PRIMARY KEY(user_id,source,message_id,idx));
CREATE VIRTUAL TABLE attachment_search_fts USING fts5(text,content='attachment_search_text',content_rowid='rowid',tokenize='trigram');
CREATE TRIGGER attachment_text_insert AFTER INSERT ON attachment_search_text BEGIN
 INSERT INTO attachment_search_fts(rowid,text) VALUES(new.rowid,new.text); END;
CREATE TRIGGER attachment_text_delete AFTER DELETE ON attachment_search_text BEGIN
 INSERT INTO attachment_search_fts(attachment_search_fts,rowid,text) VALUES('delete',old.rowid,old.text); END;
CREATE TRIGGER attachment_text_remove AFTER DELETE ON message_attachments BEGIN
 DELETE FROM attachment_search_text WHERE user_id=old.user_id AND source=old.source AND message_id=old.message_id AND idx=old.idx; END;
INSERT INTO attachment_search_text VALUES
 ('fixture-a','telegram','m11',0,'needle gamma'),
 ('fixture-a','telegram','m11',1,'needle gamma again'),
 ('fixture-a','telegram','m12',0,'needle'),
 ('fixture-a','telegram','m12',1,'gamma'),
 ('fixture-a','telegram','m13',0,'needle gamma'),
 ('fixture-a','gmail:fixture','m14',0,'needle gamma'),
 ('fixture-a','matrix:fixture','m15',0,'needle gamma'),
 ('fixture-a','telegram','deleted',0,'needle gamma'),
 ('fixture-a','telegram','alias',0,'needle gamma'),
 ('fixture-b','telegram','foreign',0,'needle gamma');
INSERT INTO message_attachments SELECT user_id,source,message_id,idx FROM attachment_search_text;
