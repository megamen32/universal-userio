UPDATE main.conversations SET
 peer_id=substr((SELECT m.message_id FROM main.messages m WHERE m.user_id=conversations.user_id
      AND m.conversation_id=conversations.id AND m.source='telegram'
      ORDER BY m.received_at LIMIT 1),1,
      instr((SELECT m.message_id FROM main.messages m WHERE m.user_id=conversations.user_id
        AND m.conversation_id=conversations.id AND m.source='telegram'
        ORDER BY m.received_at LIMIT 1),':')-1)
 WHERE source='telegram' AND peer_id='' AND EXISTS
   (SELECT 1 FROM main.messages m WHERE m.user_id=conversations.user_id
      AND m.conversation_id=conversations.id AND m.message_id GLOB '*:*');
UPDATE main.conversations SET conversation_kind='direct'
 WHERE source='telegram' AND conversation_kind='unknown'
   AND peer_id GLOB '[0-9]*' AND peer_id NOT LIKE '-%' AND peer_id!='';
UPDATE main.conversations SET conversation_kind='direct'
 WHERE (source IN ('mail','email','gmail','sms','phone','chatgpt','max')
      OR source LIKE 'gmail:%' OR source LIKE 'chatgpt:%') AND conversation_kind='unknown';
UPDATE main.conversations SET conversation_kind='group'
 WHERE source='whatsapp' AND sender LIKE '%@g.us' AND conversation_kind='unknown';
UPDATE main.conversations SET conversation_kind='direct'
 WHERE source='whatsapp' AND (sender LIKE '%@s.whatsapp.net' OR sender LIKE '%@lid')
   AND conversation_kind='unknown';
