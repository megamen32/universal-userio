-- Synthetic shared rows only; schema itself is created by the respective test.
INSERT INTO conversations(user_id,id,conversation_key,route_id,source,sender,updated_at,account_ref,peer_id) VALUES
 ('owner-a','same','same','same','telegram','fixture',1,'fixture-a','peer-a'),
 ('owner-b','same','same','same','sms','fixture',1,'fixture-b','peer-b'),
 ('owner-a','mid','mid','mid','phone','fixture',1,'fixture-phone','peer-mid'),
 ('owner-a','alias','alias','alias','phone','fixture',1,'direct-shadowed','peer-shadowed'),
 ('owner-a','legacy','legacy','legacy','telegram','fixture',1,'',''),
 ('owner-b','other-only','other-only','other-only','telegram','fixture',1,'fixture-b','peer-other');
INSERT INTO phone_conversation_aliases(user_id,old_id,canonical_id) VALUES
 ('owner-a','alias','same'),
 ('owner-b','alias','other-only'),
 ('owner-a','chain','mid'),
 ('owner-a','mid','same'),
 ('owner-a','foreign','other-only'),
 ('owner-b','b-only-alias','same');
