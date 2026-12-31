//! Existing BYOK public display and owner-local reset. The private stored
//! token value is never selected, logged, copied, validated or returned here.
//! No save, provider model, generator cache claim or readiness assertion.
use crate::AdmittedOwner;
use rusqlite::{params,Connection,OptionalExtension,Transaction};
use serde_json::{json,Value};

#[derive(Debug)]
pub(crate) enum SettingsError{Readback,Storage(rusqlite::Error)}
impl From<rusqlite::Error> for SettingsError{fn from(e:rusqlite::Error)->Self{Self::Storage(e)}}
#[derive(Debug,PartialEq)]
struct PublicRow{endpoint:String,model:String,updated:f64}
fn observe(db:&Connection,owner:&AdmittedOwner<'_>)->Result<Option<PublicRow>,SettingsError>{
    let row=db.query_row("SELECT endpoint,model,updated_at FROM main.user_ai_settings WHERE user_id=?1 COLLATE BINARY",
        [owner.user_id()],|r|Ok(PublicRow{endpoint:r.get(0)?,model:r.get(1)?,updated:r.get(2)?})).optional()?;
    if row.as_ref().is_some_and(|r|!r.updated.is_finite()){return Err(SettingsError::Readback);}
    Ok(row)
}
pub(crate) fn public_settings(db:&Connection,owner:&AdmittedOwner<'_>)->Result<Value,SettingsError>{
    Ok(match observe(db,owner)?{
        Some(row)=>json!({"endpoint":row.endpoint,"model":row.model,"has_key":true}),
        None=>json!({"endpoint":"","model":"","has_key":false}),
    })
}
pub(crate) struct StagedReset{user:String,cleared:bool,writer:usize,reader:usize}
impl StagedReset{
    fn verify(&self,db:&Connection,owner:&AdmittedOwner<'_>)->Result<(),SettingsError>{
        if self.user!=owner.user_id()||observe(db,owner)?.is_some(){return Err(SettingsError::Readback);} Ok(())
    }
    pub(crate) fn verify_committed(self,writer:&Connection,reader:&Connection,owner:&AdmittedOwner<'_>)->Result<bool,SettingsError>{
        if !writer.is_autocommit()||!reader.is_autocommit()||self.writer!=writer as *const Connection as usize||
            self.reader!=reader as *const Connection as usize{return Err(SettingsError::Readback);}
        let w=writer.unchecked_transaction()?;self.verify(&w,owner)?;w.commit()?;
        let r=reader.unchecked_transaction()?;self.verify(&r,owner)?;r.commit()?;
        Ok(self.cleared)
    }
}
/// Legacy owner-local reset under actual admitted immediate writer. The
/// nonsecret old row is the CAS; the lock prevents another credential update
/// during the same transaction. No credential value is part of the receipt.
pub(crate) fn stage_reset(tx:&Transaction<'_>,reader:&Connection,owner:&AdmittedOwner<'_>)->Result<StagedReset,SettingsError>{
    if tx.is_autocommit(){return Err(SettingsError::Readback);}
    let before=observe(tx,owner)?;
    if let Some(row)=&before{
        let changed=tx.execute("DELETE FROM main.user_ai_settings WHERE user_id=?1 COLLATE BINARY AND endpoint=?2 AND model=?3 AND updated_at=?4",
            params![owner.user_id(),row.endpoint,row.model,row.updated])?;
        if changed!=1{return Err(SettingsError::Readback);}
    }
    let staged=StagedReset{user:owner.user_id().to_owned(),cleared:before.is_some(),
        writer:&**tx as *const Connection as usize,reader:reader as *const Connection as usize};
    staged.verify(tx,owner)?;
    Ok(staged)
}
#[cfg(test)]
#[path="ai_settings_public_tests.rs"]
mod tests;
