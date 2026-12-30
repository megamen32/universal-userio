CREATE TABLE drafts(user_id TEXT,id TEXT,conversation_id TEXT,body TEXT,status TEXT,
 outbox_receipt TEXT,PRIMARY KEY(user_id,id));
INSERT INTO drafts VALUES ('foreign-owner','fixture-draft','foreign-chat',
 'foreign body','proposed','foreign receipt');
CREATE TABLE state_changes(user_id TEXT,old_status TEXT,new_status TEXT);
CREATE TRIGGER record_fixture_update AFTER UPDATE OF status ON drafts
 BEGIN INSERT INTO state_changes VALUES (OLD.user_id,OLD.status,NEW.status); END;
