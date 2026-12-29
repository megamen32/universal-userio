//! Account-owned correlation receipts. Only random IDs reserved before the
//! original RPC are eligible; no text/date search can create a mapping.
use crate::native::{hash, OwnershipGuard};
use grammers_session::types::PeerId;
use grammers_tl_types::{enums as e, Serializable};
use rusqlite::{params, Connection, OptionalExtension};
use std::{fs::OpenOptions, os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt}, time::Duration};

type Result<T> = std::result::Result<T, &'static str>;

pub(crate) struct Ledger {
    connection: Connection,
}

impl Ledger {
    pub(crate) fn open(owner: &OwnershipGuard, account: &str, create: bool) -> Result<Option<Self>> {
        if !account.strip_prefix("telegram:").and_then(|id| id.parse().ok())
            .is_some_and(|id| owner.matches(id)) { return Err("forbidden"); }
        let path=owner.directory().join(format!("scheduled-receipts-{}.sqlite",hash(account.as_bytes())));
        if create {
            match OpenOptions::new().write(true).create_new(true).mode(0o600).custom_flags(0x20000).open(&path) {
                Ok(file)=> {
                    file.sync_all().map_err(|_|"unknown")?;
                    std::fs::File::open(owner.directory()).and_then(|dir|dir.sync_all()).map_err(|_|"unknown")?;
                },
                Err(error) if error.kind()==std::io::ErrorKind::AlreadyExists=>{},
                Err(_)=>return Err("unknown"),
            }
        }
        let metadata=match std::fs::symlink_metadata(&path) {
            Ok(value)=>value,
            Err(error) if !create && error.kind()==std::io::ErrorKind::NotFound=>return Ok(None),
            Err(_)=>return Err("unknown"),
        };
        if !metadata.is_file() || metadata.nlink()!=1 || metadata.permissions().mode()&0o077!=0
            || metadata.uid()!=std::fs::metadata(owner.directory()).map_err(|_|"unknown")?.uid() {
            return Err("forbidden");
        }
        let connection=Connection::open(&path).map_err(|_|"unknown")?;
        connection.busy_timeout(Duration::from_secs(2)).map_err(|_|"unknown")?;
        connection.execute_batch("PRAGMA synchronous=FULL;
            CREATE TABLE IF NOT EXISTS attempt(random_id INTEGER PRIMARY KEY, binding TEXT NOT NULL, peer TEXT NOT NULL,
              scheduled_id INTEGER, update_hash TEXT, verified INTEGER NOT NULL DEFAULT 0, conflict INTEGER NOT NULL DEFAULT 0);
            CREATE TABLE IF NOT EXISTS publication(peer TEXT NOT NULL, scheduled_id INTEGER NOT NULL, sent_id INTEGER NOT NULL,
              update_hash TEXT NOT NULL, conflict INTEGER NOT NULL DEFAULT 0, PRIMARY KEY(peer,scheduled_id));").map_err(|_|"unknown")?;
        Ok(Some(Self {connection}))
    }

    /// Persist the immutable request and each album member's exact random ID
    /// before invoking the provider. A collision is not a new send.
    pub(crate) fn reserve(&mut self, binding: &str, peer: &str, ids: &[i64]) -> Result<bool> {
        let tx=self.connection.transaction().map_err(|_|"unknown")?;
        let mut inserted=0;
        for random in ids {
            inserted+=tx.execute("INSERT OR IGNORE INTO attempt(random_id,binding,peer) VALUES(?,?,?)",params![random,binding,peer]).map_err(|_|"unknown")?;
            let (prior,p,c):(String,String,i32)=tx.query_row("SELECT binding,peer,conflict FROM attempt WHERE random_id=?",params![random],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?))).map_err(|_|"unknown")?;
            if prior!=binding || p!=peer || c!=0 { return Err("invalid_request"); }
        }
        if inserted!=0 && inserted!=ids.len() {return Err("invalid_request")}
        tx.commit().map_err(|_|"unknown")?;
        Ok(inserted==ids.len())
    }

    /// Unknown random IDs are ignored. Conflicting provider IDs permanently
    /// invalidate the candidate rather than overwriting its history.
    pub(crate) fn map(&self, random: i64, id: i32, digest: &str) -> Result<()> {
        if id<=0 { return Ok(()); }
        self.connection.execute("UPDATE attempt SET
            conflict=CASE WHEN scheduled_id IS NOT NULL AND scheduled_id!=?2 THEN 1 ELSE conflict END,
            scheduled_id=COALESCE(scheduled_id,?2), update_hash=COALESCE(update_hash,?3)
            WHERE random_id=?1",params![random,id,digest]).map_err(|_|"unknown")?;
        Ok(())
    }

    pub(crate) fn ids(&self, binding:&str, peer:&str, randoms:&[i64]) -> Result<Option<Vec<i32>>> {
        let mut ids=Vec::new();
        for random in randoms {
            let row:Option<(String,String,Option<i32>,i32)>=self.connection.query_row(
                "SELECT binding,peer,scheduled_id,conflict FROM attempt WHERE random_id=?",params![random],
                |r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?))).optional().map_err(|_|"unknown")?;
            let Some((b,p,id,conflict))=row else {return Ok(None)};
            if b!=binding || p!=peer || conflict!=0 {return Err("unknown")}
            let Some(id)=id else {return Ok(None)};
            if ids.contains(&id) {return Err("unknown")}
            ids.push(id);
        }
        Ok(Some(ids))
    }

    /// Only exact intended-peer scheduled queue history can promote a
    /// candidate random-ID map into a verified scheduled receipt.
    pub(crate) fn mark_verified(&mut self,binding:&str,peer:&str,randoms:&[i64],ids:&[i32])->Result<()> {
        if self.ids(binding,peer,randoms)?.as_deref()!=Some(ids) {return Err("unknown")}
        let tx=self.connection.transaction().map_err(|_|"unknown")?;
        for (&random,&id) in randoms.iter().zip(ids) {
            let changed=tx.execute("UPDATE attempt SET verified=1 WHERE random_id=? AND binding=? AND peer=? AND scheduled_id=? AND conflict=0",
                params![random,binding,peer,id]).map_err(|_|"unknown")?;
            if changed!=1 {return Err("unknown")}
        }
        tx.commit().map_err(|_|"unknown")
    }

    fn publish(&self, peer:&str, scheduled:i32, sent:i32, digest:&str) -> Result<()> {
        if scheduled<=0 || sent<=0 {return Ok(())}
        // Keep only publication evidence for previously mapped scheduled IDs
        // in the exact peer. An unrelated account/peer event cannot bind.
        self.connection.execute("INSERT INTO publication(peer,scheduled_id,sent_id,update_hash)
            SELECT ?1,?2,?3,?4 WHERE EXISTS(SELECT 1 FROM attempt WHERE peer=?1 AND scheduled_id=?2 AND conflict=0)
            ON CONFLICT(peer,scheduled_id) DO UPDATE SET conflict=CASE WHEN sent_id!=excluded.sent_id THEN 1 ELSE conflict END",
            params![peer,scheduled,sent,digest]).map_err(|_|"unknown")?;
        Ok(())
    }

    #[allow(dead_code)] // internal evidence, not a new public credential or status surface
    pub(crate) fn published(&self,binding:&str,peer:&str,randoms:&[i64])->Result<Option<Vec<i32>>> {
        let Some(ids)=self.ids(binding,peer,randoms)? else {return Ok(None)};
        let mut sent=Vec::new();
        for (random,id) in randoms.iter().zip(ids) {
            let verified:i32=self.connection.query_row("SELECT verified FROM attempt WHERE random_id=? AND conflict=0",
                params![random],|r|r.get(0)).map_err(|_|"unknown")?;
            if verified!=1 {return Ok(None)}
            let row:Option<(i32,i32)>=self.connection.query_row("SELECT sent_id,conflict FROM publication WHERE peer=? AND scheduled_id=?",
                params![peer,id],|r|Ok((r.get(0)?,r.get(1)?))).optional().map_err(|_|"unknown")?;
            let Some((id,conflict))=row else {return Ok(None)};
            if conflict!=0 || sent.contains(&id) {return Err("unknown")}
            sent.push(id);
        }
        Ok(Some(sent))
    }
}

fn peer_ref(peer:&e::Peer)->Option<String> {
    let id=match peer {
        e::Peer::User(v)=>PeerId::user(v.user_id),
        e::Peer::Chat(v)=>PeerId::chat(v.chat_id),
        e::Peer::Channel(v)=>PeerId::channel(v.channel_id),
    }?;
    id.bot_api_dialog_id().map(|v|v.to_string())
}

/// Replay-safe: commit receipts before the incoming consumer advances the
/// grammers checkpoint. If persistence fails, its existing restart/gap path
/// must re-read the batch rather than silently drop correlation.
pub(crate) fn record_batch(owner:&OwnershipGuard,account:&str,batch:&[e::Update])->Result<()> {
    if !batch.iter().any(|u|matches!(u,e::Update::MessageId(_)|e::Update::DeleteScheduledMessages(_))) {return Ok(())}
    let Some(ledger)=Ledger::open(owner,account,false)? else {return Ok(())};
    for update in batch {
        if let e::Update::MessageId(v)=update {
            ledger.map(v.random_id,v.id,&hash(&update.to_bytes()))?;
        }
    }
    for update in batch {
        if let e::Update::DeleteScheduledMessages(v)=update {
            let (Some(peer),Some(sent))=(peer_ref(&v.peer),v.sent_messages.as_ref()) else {continue};
            if sent.len()!=v.messages.len() {continue}
            let digest=hash(&update.to_bytes());
            for (&scheduled,&real) in v.messages.iter().zip(sent) {ledger.publish(&peer,scheduled,real,&digest)?;}
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use grammers_tl_types::types as t;
    #[test]
    fn lost_response_catchup_survives_restart_and_is_peer_bound() {
        let root=tempfile::tempdir().unwrap();
        std::fs::set_permissions(root.path(),std::fs::Permissions::from_mode(0o700)).unwrap();
        let owner=OwnershipGuard::live(root.path(),"telegram:123",&[42;256]).unwrap();
        let mut ledger=Ledger::open(&owner,"telegram:123",true).unwrap().unwrap();
        ledger.reserve("request-hash","12",&[100,101]).unwrap();
        assert_eq!(ledger.ids("request-hash","12",&[100,101]).unwrap(),None);
        drop(ledger); // original RPC response is lost
        let batch=vec![e::Update::MessageId(t::UpdateMessageId {id:77,random_id:100}),
                       e::Update::MessageId(t::UpdateMessageId {id:78,random_id:101})];
        record_batch(&owner,"telegram:123",&batch).unwrap();
        record_batch(&owner,"telegram:123",&batch).unwrap(); // checkpoint replay
        let mut ledger=Ledger::open(&owner,"telegram:123",false).unwrap().unwrap();
        assert_eq!(ledger.ids("request-hash","12",&[100,101]).unwrap(),Some(vec![77,78]));
        assert!(ledger.ids("another-request","12",&[100,101]).is_err());
        assert!(ledger.ids("request-hash","13",&[100,101]).is_err());
        assert!(record_batch(&owner,"telegram:124",&batch).is_err());
        let publication=|peer,sent|e::Update::DeleteScheduledMessages(t::UpdateDeleteScheduledMessages {
            peer:e::Peer::User(t::PeerUser {user_id:peer}), messages:vec![77,78], sent_messages:sent
        });
        record_batch(&owner,"telegram:123",&[publication(13,Some(vec![900,901]))]).unwrap();
        record_batch(&owner,"telegram:123",&[publication(12,None)]).unwrap();
        assert_eq!(ledger.published("request-hash","12",&[100,101]).unwrap(),None);
        record_batch(&owner,"telegram:123",&[publication(12,Some(vec![900,901]))]).unwrap();
        // Candidate maps alone are not proof of scheduling or publishing.
        assert_eq!(ledger.published("request-hash","12",&[100,101]).unwrap(),None);
        ledger.mark_verified("request-hash","12",&[100,101],&[77,78]).unwrap();
        assert_eq!(ledger.published("request-hash","12",&[100,101]).unwrap(),Some(vec![900,901]));
        ledger.map(100,999,"conflict").unwrap();
        assert!(ledger.ids("request-hash","12",&[100,101]).is_err());
    }
}
