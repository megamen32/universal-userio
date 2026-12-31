UPDATE main.conversations SET account_ref=?1
WHERE user_id=?2 AND id=?3 AND account_ref='' AND source IS ?4
