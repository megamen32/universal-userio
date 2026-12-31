//! Exact local reply-account pinning for an already admitted operation.
//! No account grant or provider action. The actual direct REST caller
//! retains the write admission and supplies the selected transaction.
use super::{lookup_conversation_identity,ConversationIdentity};
use crate::AdmittedOwner;
use rusqlite::{params, Connection, Transaction, TransactionBehavior};

#[derive(Debug)]
pub(crate) enum AccountPinError {
    UnexpectedReadback,
    Storage(rusqlite::Error),
}

impl From<rusqlite::Error> for AccountPinError {
    fn from(error: rusqlite::Error) -> Self {
        Self::Storage(error)
    }
}

/// Legacy SQLiteUserIOStore.set_conversation_account: false for a missing
/// scoped conversation or a protected account, true for the same account
/// even while a pending approval pins it. Read alias, check pending drafts
/// and immutable phone key, update, and verify exact row before commit.
pub(crate) fn pin_account(
    connection: &mut Connection,
    owner: &AdmittedOwner<'_>,
    conversation_id: &str,
    raw_account: &str,
) -> Result<bool, AccountPinError> {
    let tx=connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let (updated,_)=mutate_pin(&tx,owner,conversation_id,raw_account)?;
    tx.commit()?;
    Ok(updated)
}

fn mutate_pin(tx:&Transaction<'_>,owner:&AdmittedOwner<'_>,conversation_id:&str,raw_account:&str)
    ->Result<(bool,Option<ConversationIdentity>),AccountPinError>{
    if tx.is_autocommit(){return Err(AccountPinError::UnexpectedReadback);}
    let account = raw_account.trim_matches(|c: char| c.is_whitespace() || matches!(c, '\u{001c}'..='\u{001f}'));
    let Some(mut selected) = lookup_conversation_identity(tx, owner, conversation_id)? else {
        return Ok((false,None));
    };
    let changed = tx.execute(include_str!("conversation_account_pin.sql"),params![owner.user_id(), selected.id, account])?;
    if changed == 0 {
        if lookup_conversation_identity(tx,owner,conversation_id)?.as_ref()!=Some(&selected){return Err(AccountPinError::UnexpectedReadback);}
        return Ok((false,Some(selected)));
    }
    if changed != 1 {return Err(AccountPinError::UnexpectedReadback);}
    // The selected canonical id must be read back directly. Resolving it
    // through aliases again could select a different row in a chain.
    let observed: (String, String, String, String, String) = tx.query_row(
        "SELECT user_id,id,source,peer_id,account_ref FROM conversations WHERE user_id=?1 AND id=?2",
        params![owner.user_id(), selected.id],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
    )?;
    if observed.0 != owner.user_id()||observed.1 != selected.id||observed.2 != selected.source||
        observed.3 != selected.peer_id||observed.4 != account{
        return Err(AccountPinError::UnexpectedReadback);
    }
    selected.account_ref=account.to_owned();
    if lookup_conversation_identity(tx,owner,conversation_id)?.as_ref()!=Some(&selected){return Err(AccountPinError::UnexpectedReadback);}
    Ok((true,Some(selected)))
}

pub(crate) struct StagedAccountPin{
    owner:String,raw_id:String,expected:Option<ConversationIdentity>,updated:bool,writer:usize,reader:usize,
}
impl StagedAccountPin{
    fn verify(&self,db:&Connection,owner:&AdmittedOwner<'_>)->Result<(),AccountPinError>{
        if self.owner!=owner.user_id()||lookup_conversation_identity(db,owner,&self.raw_id)?!=self.expected{
            return Err(AccountPinError::UnexpectedReadback);
        }Ok(())
    }
    pub(crate) fn verify_committed(self,writer:&Connection,reader:&Connection,owner:&AdmittedOwner<'_>)->Result<bool,AccountPinError>{
        if !writer.is_autocommit()||!reader.is_autocommit()||self.writer!=writer as *const Connection as usize||
            self.reader!=reader as *const Connection as usize{return Err(AccountPinError::UnexpectedReadback);}
        let w=writer.unchecked_transaction()?;self.verify(&w,owner)?;w.commit()?;
        let r=reader.unchecked_transaction()?;self.verify(&r,owner)?;r.commit()?;
        Ok(self.updated)
    }
}
/// Actual direct REST caller already selected the writable owner transaction.
/// Assignment is local metadata, never a new account/send grant.
pub(crate) fn stage_account_pin(tx:&Transaction<'_>,reader:&Connection,owner:&AdmittedOwner<'_>,conversation_id:&str,raw_account:&str)
    ->Result<StagedAccountPin,AccountPinError>{
    let(updated,expected)=mutate_pin(tx,owner,conversation_id,raw_account)?;
    let staged=StagedAccountPin{owner:owner.user_id().to_owned(),raw_id:conversation_id.to_owned(),expected,updated,
        writer:&**tx as *const Connection as usize,reader:reader as *const Connection as usize};
    staged.verify(tx,owner)?;
    Ok(staged)
}

#[cfg(test)]
#[path = "conversation_account_pin_tests.rs"]
mod tests;
