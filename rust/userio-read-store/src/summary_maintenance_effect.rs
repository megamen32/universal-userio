//! Actual isolated legacy constructor summary maintenance. The only caller
//! has already entered the rollback-owned ordinary constructor transaction.
use super::require_isolated;
use crate::owner_context_preference::project_summary_settings;
use crate::summary_retention_private_plan::{
    stale_candidates, summary_maintenance_proposal_compose::python_strip, ConversationMetadata,
    ProjectedOwnerSettings, SummaryMetadata,
};
use rusqlite::{params, Transaction};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug)]
pub(crate) enum SummaryEffectError {
    Isolation,
    Storage(rusqlite::Error),
    Incoherent,
}
impl From<rusqlite::Error> for SummaryEffectError {
    fn from(error: rusqlite::Error) -> Self {
        Self::Storage(error)
    }
}
#[derive(Clone, Debug, PartialEq)]
struct SummaryRow {
    owner: String,
    conversation: String,
    body: String,
    updated_at: f64,
    through_row: i64,
    through_id: String,
    count: i64,
}
fn snapshot(tx: &Transaction<'_>,owner:Option<&str>) -> Result<Vec<SummaryRow>, SummaryEffectError> {
    let mut stmt=tx.prepare("SELECT user_id,conversation_id,summary,updated_at,through_message_rowid,through_message_id,summarized_message_count FROM main.conversation_summaries WHERE (?1 IS NULL OR user_id=?1 COLLATE BINARY) ORDER BY user_id,conversation_id")?;
    let rows = stmt.query_map([owner], |r| {
        Ok(SummaryRow {
            owner: r.get(0)?,
            conversation: r.get(1)?,
            body: r.get(2)?,
            updated_at: r.get(3)?,
            through_row: r.get(4)?,
            through_id: r.get(5)?,
            count: r.get(6)?,
        })
    })?;
    Ok(rows.collect::<Result<_, _>>()?)
}
fn preferences(
    tx: &Transaction<'_>,
    owner: &str,
) -> Result<BTreeMap<String, String>, SummaryEffectError> {
    let mut stmt=tx.prepare("SELECT key,value FROM main.user_preferences WHERE user_id=?1 AND key IN ('summary_token_budget','summary_retention_days','summary_cache_channels','summary_cache_conversation_kinds')")?;
    let rows = stmt.query_map([owner], |r| Ok((r.get(0)?, r.get(1)?)))?;
    let mut out = BTreeMap::new();
    for row in rows {
        let (key, value) = row?;
        if out.insert(key, value).is_some() {
            return Err(SummaryEffectError::Incoherent);
        }
    }
    Ok(out)
}
fn conversations(
    tx: &Transaction<'_>,
    owner: &str,
) -> Result<Vec<(String, String, Option<String>)>, SummaryEffectError> {
    let mut stmt=tx.prepare("SELECT c.id,c.source,c.conversation_kind FROM main.conversations c JOIN main.conversation_summaries s ON s.user_id=c.user_id AND s.conversation_id=c.id WHERE c.user_id=?1")?;
    let rows = stmt.query_map([owner], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
    Ok(rows.collect::<Result<_, _>>()?)
}
fn stage_owner_summary_rows(tx:&Transaction<'_>,owner:&str,before:&[SummaryRow],config:serde_json::Value,now:f64)->Result<Vec<SummaryRow>,SummaryEffectError>{
    use SummaryEffectError::Incoherent;
    if before.iter().any(|r|r.owner!=owner)||!now.is_finite(){return Err(Incoherent);}
    let mut expected=Vec::new();
        let ctx = &config["context"];
        let limit = ctx["summary_token_budget"].as_u64().ok_or(Incoherent)? as usize;
        let retention = ctx["summary_retention_days"].as_u64().ok_or(Incoherent)?;
        let now = if retention > 0 { now } else { 0.0 };
        let owned: Vec<&SummaryRow> = before.iter().collect();
        let metadata: Vec<_> = owned
            .iter()
            .map(|r| SummaryMetadata {
                owner,
                conversation: &r.conversation,
                updated_at: r.updated_at,
            })
            .collect();
        let chats = conversations(tx, owner)?;
        let conversations: Vec<_> = chats
            .iter()
            .map(|(id, source, kind)| ConversationMetadata {
                owner,
                id,
                source,
                kind: kind.as_deref(),
            })
            .collect();
        let stale = stale_candidates(
            owner,
            &ProjectedOwnerSettings {
                owner,
                context_projection: &config,
            },
            now,
            &metadata,
            &conversations,
        )
        .map_err(|_| Incoherent)?;
        // Legacy trim pass precedes its delete pass for every owner.
        let mut bounded = Vec::new();
        for row in owned {
            let body = userio_core::prefix_for_tokens(python_strip(&row.body), limit);
            if body != row.body {
                if tx.execute(
                    include_str!("summary_maintenance_update.sql"),
                    params![body, owner, row.conversation, row.body, row.updated_at],
                )? != 1
                {
                    return Err(Incoherent);
                }
            }
            let mut projected = (*row).clone();
            projected.body = body.to_owned();
            bounded.push(projected);
        }
        for row in bounded {
            if stale.contains(&row.conversation.as_str()) {
                if tx.execute(
                    include_str!("summary_maintenance_delete.sql"),
                    params![owner, row.conversation, row.body, row.updated_at],
                )? != 1
                {
                    return Err(Incoherent);
                }
            } else {
                expected.push(row)
            }
        }

    if snapshot(tx,Some(owner))?!=expected{return Err(Incoherent);}
    Ok(expected)
}

pub(crate) fn stage_isolated_summary_maintenance(
    tx:&Transaction<'_>,mut clock:impl FnMut()->Result<f64,SummaryEffectError>,
)->Result<(),SummaryEffectError>{
    use SummaryEffectError::Incoherent;
    require_isolated(tx).map_err(|_|SummaryEffectError::Isolation)?;
    let before=snapshot(tx,None)?;
    let owners:BTreeSet<&str>=before.iter().map(|r|r.owner.as_str()).collect();
    let mut expected=Vec::new();
    for owner in owners {
        let config=project_summary_settings(&preferences(tx,owner)?).map_err(|_|Incoherent)?;
        let retention=config["context"]["summary_retention_days"].as_u64().ok_or(Incoherent)?;
        let now=if retention>0{clock()?}else{0.};
        let owned:Vec<_>=before.iter().filter(|r|r.owner==owner).cloned().collect();
        expected.extend(stage_owner_summary_rows(tx,owner,&owned,config,now)?);
    }
    if snapshot(tx,None)?!=expected{return Err(Incoherent);}
    Ok(())
}

/// Existing per-user summary maintenance as part of the actual selected
/// workspace claim response transaction, never a global startup sweep.
pub(crate) fn stage_selected_summary_maintenance(tx:&Transaction<'_>,owner:&crate::AdmittedOwner<'_>,now:f64)->Result<(),SummaryEffectError>{
    use SummaryEffectError::Incoherent;
    if tx.is_autocommit(){return Err(Incoherent);}
    let user=owner.user_id();
    let before=snapshot(tx,Some(user))?;
    let config=project_summary_settings(&preferences(tx,user)?).map_err(|_|Incoherent)?;
    stage_owner_summary_rows(tx,user,&before,config,now)?;
    Ok(())
}
#[cfg(test)]
#[path = "summary_maintenance_effect_tests.rs"]
mod tests;


// Read-only view of the same selected summary maintenance policy. The legacy
// GET trims/deletes opportunistically; the retained read connection supplies
// the same visible value without mutating state or widening route authority.
pub(crate) fn projected_selected_summary(
    tx:&Transaction<'_>,owner:&crate::AdmittedOwner<'_>,conversation:&str,
    source:&str,kind:&str,message:&str,message_source:&str,now:f64,
)->Result<String,SummaryEffectError>{
    use SummaryEffectError::Incoherent;
    use rusqlite::OptionalExtension;
    let user=owner.user_id();
    let row:Option<(String,i64,f64)>=tx.query_row(
        "SELECT summary,through_message_rowid,updated_at FROM main.conversation_summaries WHERE user_id=?1 COLLATE BINARY AND conversation_id=?2 COLLATE BINARY",
        params![user,conversation],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?)),
    ).optional()?;
    let Some((summary,through,updated_at))=row else{return Ok(String::new())};
    let config=project_summary_settings(&preferences(tx,user)?).map_err(|_|Incoherent)?;
    let summaries=[SummaryMetadata{owner:user,conversation,updated_at}];
    let chats=[ConversationMetadata{owner:user,id:conversation,source,kind:Some(kind)}];
    let settings=ProjectedOwnerSettings{owner:user,context_projection:&config};
    if !stale_candidates(user,&settings,now,&summaries,&chats).map_err(|_|Incoherent)?.is_empty(){return Ok(String::new());}
    let Some(anchor)=crate::owner_messages_after_metadata::resolve_store_anchor_snapshot(tx,owner,conversation,message,message_source,None)
        .map_err(|_|Incoherent)? else{return Ok(String::new())};
    let beyond:bool=tx.query_row(include_str!("workspace_claim_context_summary_fence.sql"),
        params![user,conversation,through,anchor],|r|r.get(0))?;
    if beyond{return Ok(String::new());}
    let limit=config["context"]["summary_token_budget"].as_u64().ok_or(Incoherent)? as usize;
    Ok(userio_core::prefix_for_tokens(python_strip(&summary),limit).to_owned())
}

// Opaque owner-only maintenance readback retained by actual context settings
// writer. The cache bodies are never exposed in the REST settings response.
pub(crate) struct SelectedSummaryReceipt { owner:String,expected:Vec<SummaryRow> }
impl SelectedSummaryReceipt {
    pub(crate) fn verify_snapshot(&self,tx:&Transaction<'_>,owner:&crate::AdmittedOwner<'_>)->Result<(),SummaryEffectError>{
        if self.owner!=owner.user_id()||snapshot(tx,Some(owner.user_id()))?!=self.expected{return Err(SummaryEffectError::Incoherent);}
        Ok(())
    }
}
pub(crate) fn stage_selected_summary_maintenance_receipt(tx:&Transaction<'_>,owner:&crate::AdmittedOwner<'_>,now:f64)->Result<SelectedSummaryReceipt,SummaryEffectError>{
    stage_selected_summary_maintenance(tx,owner,now)?;
    Ok(SelectedSummaryReceipt{owner:owner.user_id().to_owned(),expected:snapshot(tx,Some(owner.user_id()))?})
}
