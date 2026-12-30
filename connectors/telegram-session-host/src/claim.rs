use anyhow::Result;
use rusqlite::{Connection, params};

pub(super) fn create_store(db: &Connection) -> Result<()> {
    db.execute_batch("CREATE TABLE IF NOT EXISTS account_claims(account TEXT PRIMARY KEY, holder TEXT NOT NULL, expires_at INTEGER NOT NULL);")?;
    Ok(())
}

pub(super) fn take(db: &Connection, account: &str, holder: &str, now: i64, lease: i64) -> Result<bool> {
    create_store(db)?;
    let changed = db.execute(
        "INSERT INTO account_claims(account,holder,expires_at) VALUES(?1,?2,?3)
         ON CONFLICT(account) DO UPDATE SET holder=excluded.holder, expires_at=excluded.expires_at
         WHERE account_claims.expires_at <= ?4 OR account_claims.holder = ?2",
        params![account, holder, now + lease, now],
    )?;
    Ok(changed == 1)
}

pub(super) fn renew(db: &Connection, account: &str, holder: &str, now: i64, lease: i64) -> Result<bool> {
    create_store(db)?;
    Ok(db.execute("UPDATE account_claims SET expires_at=?1 WHERE account=?2 AND holder=?3 AND expires_at>?4", params![now + lease, account, holder, now])? == 1)
}

pub(super) fn release(db: &Connection, account: &str, holder: &str) -> Result<()> {
    create_store(db)?;
    db.execute("DELETE FROM account_claims WHERE account=?1 AND holder=?2", params![account, holder])?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use rusqlite::Connection;

    #[test]
    fn two_replicas_never_read_one_account() {
        let db = Connection::open_in_memory().unwrap();
        assert!(take(&db, "telegram:42", "replica-a", 100, 30).unwrap());
        assert!(!take(&db, "telegram:42", "replica-b", 101, 30).unwrap());
        assert!(renew(&db, "telegram:42", "replica-a", 110, 30).unwrap());
        assert!(!renew(&db, "telegram:42", "replica-b", 110, 30).unwrap());
    }

    #[test]
    fn expired_claim_is_taken_over() {
        let db = Connection::open_in_memory().unwrap();
        assert!(take(&db, "telegram:42", "replica-a", 100, 10).unwrap());
        assert!(take(&db, "telegram:42", "replica-b", 111, 10).unwrap());
        assert!(!renew(&db, "telegram:42", "replica-a", 111, 10).unwrap());
    }
}
