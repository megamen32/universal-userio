//! Why the provider holds the account back. The host tells it once, in the refused
//! operation; it is kept here so that a reader of the account feed can learn it later.
use super::*;

const SHOWN: i64 = 20;
/// The same reason again within an hour is the same restriction.
const REPEAT_SECONDS: i64 = 3600;

pub(super) const SCHEMA: &str = "CREATE TABLE IF NOT EXISTS restrictions(seq INTEGER PRIMARY KEY AUTOINCREMENT,
    account TEXT,operation TEXT,at INTEGER,reason TEXT,code TEXT,wait INTEGER,UNIQUE(account,operation));";

#[derive(Debug, PartialEq)]
struct Notice {
    reason: &'static str,
    code: String,
    wait: Option<i64>,
}

/// Only refusals of the whole account. A closed chat or a blocked sender is not one, and a
/// flood wait of a read says nothing about writing.
fn notice(op: &V, writes: bool) -> Option<Notice> {
    let host = op["error"]["code"].as_str()?;
    let raw = op["error"]["telegram_error"].as_str().unwrap_or(host);
    let (name, wait) = match raw.rsplit_once('_') {
        Some((name, tail)) if tail.parse::<i64>().is_ok() => (name, tail.parse().ok()),
        _ => (raw, None),
    };
    let reason = match host {
        // The host files waits of accounts without Premium here too; they are about files.
        "peer_flood" if !name.starts_with("FLOOD_PREMIUM") => "first_contact_blocked",
        "flood_wait" if writes => "wait",
        "AUTH_KEY_DUPLICATED" => "session_conflict",
        "SESSION_DEAD" | "session_dead" => "session_ended",
        "ACCOUNT_DEACTIVATED" => "account_banned",
        _ => return None,
    };
    Some(Notice {
        reason,
        code: name.to_ascii_uppercase(),
        wait: wait.filter(|_| reason == "wait"),
    })
}

fn keep(db: &Connection, account: &str, op: &V, writes: bool, now: i64) -> Result<()> {
    let Some(n) = notice(op, writes) else {
        return Ok(());
    };
    db.execute(
        "INSERT OR IGNORE INTO restrictions(account,operation,at,reason,code,wait)
         SELECT ?1,?2,?3,?4,?5,?6 WHERE NOT EXISTS(
             SELECT 1 FROM restrictions WHERE account=?1 AND reason=?4 AND at>?3-?7)",
        params![
            account,
            op["operation_id"].as_str(),
            now,
            n.reason,
            n.code,
            n.wait,
            REPEAT_SECONDS
        ],
    )?;
    Ok(())
}

fn list(db: &Connection, account: &str) -> Result<Vec<V>> {
    let mut stmt = db.prepare(
        "SELECT at,reason,code,wait FROM restrictions WHERE account=? ORDER BY seq DESC LIMIT ?",
    )?;
    let mut rows = stmt
        .query_map(params![account, SHOWN], |r| {
            Ok(
                json!({"at":r.get::<_, i64>(0)?,"reason":r.get::<_, String>(1)?,
                "code":r.get::<_, String>(2)?,"wait_seconds":r.get::<_, Option<i64>>(3)?}),
            )
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    rows.reverse();
    Ok(rows)
}

impl AccountApp {
    /// Never fails the operation itself. A connection of its own: callers may hold `claims`.
    pub(super) fn notice(&self, op: &V, writes: bool) {
        let db = self.notices.lock().unwrap();
        if keep(&db, &self.account, op, writes, Utc::now().timestamp()).is_err() {
            eprintln!("restriction not recorded");
        }
    }
    pub(super) fn restrictions(&self) -> Result<Vec<V>> {
        list(&self.notices.lock().unwrap(), &self.account)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn failed(id: &str, code: &str, telegram: Option<&str>) -> V {
        json!({"operation_id":id,"state":"failed","error":{"code":code,"telegram_error":telegram}})
    }

    #[test]
    fn a_refusal_names_what_it_holds_back() {
        let reason = |code, telegram, writes| {
            notice(&failed("1", code, telegram), writes).map(|n| (n.reason, n.code, n.wait))
        };
        assert_eq!(
            reason("peer_flood", Some("PEER_FLOOD"), true),
            Some(("first_contact_blocked", "PEER_FLOOD".into(), None))
        );
        assert_eq!(
            reason("flood_wait", Some("FLOOD_WAIT_86400"), true),
            Some(("wait", "FLOOD_WAIT".into(), Some(86400)))
        );
        assert_eq!(
            reason("ACCOUNT_DEACTIVATED", Some("USER_DEACTIVATED_BAN"), false).map(|n| n.0),
            Some("account_banned")
        );
        assert_eq!(
            reason("session_dead", None, false).map(|n| n.0),
            Some("session_ended")
        );
        // The wait of a read, of a file, and a refusal of one chat are not about the account.
        assert_eq!(reason("flood_wait", Some("FLOOD_WAIT_30"), false), None);
        assert_eq!(
            reason("peer_flood", Some("FLOOD_PREMIUM_WAIT_5"), true),
            None
        );
        assert_eq!(reason("chat_write_forbidden", None, true), None);
        assert_eq!(notice(&json!({"state":"failed"}), true), None);
    }

    #[test]
    fn one_restriction_is_kept_once() {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(SCHEMA).unwrap();
        let flood = |id| failed(id, "peer_flood", Some("PEER_FLOOD"));
        for (id, at) in [("1", 100), ("2", 200), ("3", 5000), ("1", 9000)] {
            keep(&db, "a", &flood(id), true, at).unwrap();
        }
        keep(&db, "b", &flood("9"), true, 300).unwrap();
        let at = |account| -> Vec<_> {
            let rows = list(&db, account).unwrap();
            rows.iter().map(|r| r["at"].as_i64().unwrap()).collect()
        };
        assert_eq!((at("a"), at("b")), (vec![100, 5000], vec![300]));
    }
}
