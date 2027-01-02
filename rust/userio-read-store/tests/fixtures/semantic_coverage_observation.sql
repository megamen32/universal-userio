CREATE TABLE messages(user_id TEXT,conversation_id TEXT,body TEXT,deleted_at REAL);
CREATE TABLE search_vector_namespace_v2(user_id TEXT,fingerprint TEXT,collection TEXT,checkpoint INTEGER,PRIMARY KEY(user_id,fingerprint),UNIQUE(user_id,collection));
CREATE TABLE search_vector_state_v2(user_id TEXT,fingerprint TEXT,message_rowid INTEGER,conversation_id TEXT,state TEXT,chunks INTEGER,PRIMARY KEY(user_id,fingerprint,message_rowid));
CREATE TABLE search_vector_queue_v2(user_id TEXT,fingerprint TEXT,message_rowid INTEGER,PRIMARY KEY(user_id,fingerprint,message_rowid));
INSERT INTO messages(rowid,user_id,conversation_id,body,deleted_at) VALUES
 (1,'fictional-owner','a','toy alpha',NULL),
 (2,'fictional-owner','a','toy deleted',1),
 (3,'fictional-owner','b','   ',NULL),
 (4,'fictional-owner','b','toy beta',NULL),
 (5,'fictional-owner','other','toy other',NULL),
 (6,'fictional-owner','a','toy another',NULL),
 (7,'fictional-owner','a','',NULL),
 (20,'fictional-owner','other','toy deleted max',2),
 (99,'fictional-foreign','a','toy foreign',NULL);
INSERT INTO search_vector_namespace_v2 VALUES
 ('fictional-owner','aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa','fictional-collection',12),
 ('fictional-owner','bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb','old-fictional-collection',88),
 ('fictional-foreign','aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa','foreign-fictional-collection',99);
INSERT INTO search_vector_state_v2 VALUES
 ('fictional-owner','aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa',1,'a','indexed',2),
 ('fictional-owner','aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa',2,'a','indexed',3),
 ('fictional-owner','aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa',4,'b','partial',1),
 ('fictional-owner','aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa',5,'other','error',0),
 ('fictional-owner','aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa',6,'a','error',0),
 ('fictional-owner','aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa',30,'b','indexed',4),
 ('fictional-owner','bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb',6,'a','indexed',99),
 ('fictional-foreign','aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa',99,'a','indexed',99);
INSERT INTO search_vector_queue_v2 VALUES
 ('fictional-owner','aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa',1),
 ('fictional-owner','aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa',4),
 ('fictional-owner','aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa',5),
 ('fictional-owner','aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa',6),
 ('fictional-owner','aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa',7),
 ('fictional-owner','aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa',30),
 ('fictional-owner','aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa',40),
 ('fictional-owner','bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb',6),
 ('fictional-foreign','aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa',99);
