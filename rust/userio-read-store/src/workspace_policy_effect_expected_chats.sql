WITH p AS (
 SELECT c.user_id,c.id,c.conversation_key,c.source,c.account_ref,c.sender,c.conversation_kind,
    CASE WHEN c.source='telegram' AND c.peer_id='' AND EXISTS
      (SELECT 1 FROM main.messages m WHERE m.user_id=c.user_id
         AND m.conversation_id=c.id AND m.message_id GLOB '*:*')
    THEN substr((SELECT m.message_id FROM main.messages m WHERE m.user_id=c.user_id
          AND m.conversation_id=c.id AND m.source='telegram' ORDER BY m.received_at LIMIT 1),1,
          instr((SELECT m.message_id FROM main.messages m WHERE m.user_id=c.user_id
            AND m.conversation_id=c.id AND m.source='telegram' ORDER BY m.received_at LIMIT 1),':')-1)
    ELSE c.peer_id END AS peer
 FROM main.conversations c
)
SELECT user_id,id,conversation_key,source,account_ref,peer,sender,
 CASE
   WHEN conversation_kind!='unknown' THEN conversation_kind
   WHEN source='telegram' AND peer GLOB '[0-9]*' AND peer NOT LIKE '-%' AND peer!='' THEN 'direct'
   WHEN source IN ('mail','email','gmail','sms','phone','chatgpt','max') OR source LIKE 'gmail:%' OR source LIKE 'chatgpt:%' THEN 'direct'
   WHEN source='whatsapp' AND sender LIKE '%@g.us' THEN 'group'
   WHEN source='whatsapp' AND (sender LIKE '%@s.whatsapp.net' OR sender LIKE '%@lid') THEN 'direct'
   ELSE conversation_kind
 END
FROM p ORDER BY user_id,id
