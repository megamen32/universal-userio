UPDATE messages SET received_at=10.1 WHERE user_id='owner-a' AND source='telegram' AND message_id='a';
UPDATE draft_context_snapshots SET context_json='{"source": "telegram", "message_id": "a", "body": "First", "received_at": 10.1, "fingerprint": "795700c862cd562bcb02c67999212a0821606ff241c5eefcc9bf4a7d39683542"}' WHERE user_id='owner-a' AND draft_id='fixture-tg-draft';
