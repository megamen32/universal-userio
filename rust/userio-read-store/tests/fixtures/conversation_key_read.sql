CREATE TABLE conversations(user_id TEXT NOT NULL,id TEXT NOT NULL,conversation_key TEXT NOT NULL,
    source TEXT NOT NULL,account_ref TEXT NOT NULL,PRIMARY KEY(user_id,id),UNIQUE(user_id,conversation_key));
CREATE TABLE phone_conversation_aliases(user_id TEXT NOT NULL,old_id TEXT NOT NULL,canonical_id TEXT NOT NULL,
    PRIMARY KEY(user_id,old_id));
INSERT INTO conversations VALUES
 ('fictional-a','old','telegram:telegram:fictional-a:101','telegram','telegram:fictional-a'),
 ('fictional-a','canonical','local:canonical','local',''),
 ('fictional-a','second','telegram:telegram:fictional-b:101','telegram','telegram:fictional-b'),
 ('fictional-a','mail-shared','email:fictional','gmail','legacy-account'),
 ('fictional-a','imap-private','email:fictional-link:fictional','email:fictional-link','imap-account'),
 ('fictional-a','plain','local:plain','local',''),
 ('fictional-a','dangling','local:dangling','local',''),
 ('fictional-b','old','telegram:telegram:fictional-a:101','telegram','telegram:fictional-a');
INSERT INTO phone_conversation_aliases VALUES
 ('fictional-a','old','canonical'),('fictional-a','canonical','second'),
 ('fictional-a','dangling','missing-target'),('fictional-b','plain','foreign-only'),
 ('fictional-b','old','foreign-canonical');
