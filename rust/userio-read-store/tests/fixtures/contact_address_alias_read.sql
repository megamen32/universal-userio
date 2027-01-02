CREATE TABLE contact_address_aliases(user_id TEXT NOT NULL,address TEXT NOT NULL,conversation_id TEXT NOT NULL,
    PRIMARY KEY(user_id,address));
CREATE TABLE phone_conversation_aliases(user_id TEXT NOT NULL,old_id TEXT NOT NULL,canonical_id TEXT NOT NULL,
    PRIMARY KEY(user_id,old_id));
INSERT INTO contact_address_aliases VALUES
 ('fictional-owner-a','fictional-contact-marker','old'),
 ('fictional-owner-a','other-marker','plain'),
 ('fictional-owner-a','dangling-marker','dangling'),
 ('fictional-owner-b','fictional-contact-marker','old');
INSERT INTO phone_conversation_aliases VALUES
 ('fictional-owner-a','old','canonical'),('fictional-owner-a','canonical','not-second-hop'),
 ('fictional-owner-a','dangling','missing-target'),('fictional-owner-b','plain','foreign-only'),
 ('fictional-owner-b','old','foreign-canonical');
