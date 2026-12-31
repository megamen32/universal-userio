//! Fixed deny-only continuation of an already staged ignore_chat feedback.
//! No generic policy action, allow rule, authority, external effect or commit.
use super::{CompleteFeedbackError, StoredFeedbackMetadata};
use rusqlite::{params, OptionalExtension, Transaction};

const REASON: &str = "importance triage feedback";

fn scope(
    tx: &Transaction<'_>,
    stored: &StoredFeedbackMetadata,
) -> Result<(String, String, String), CompleteFeedbackError> {
    use CompleteFeedbackError::PolicyConflict;
    // The existing event lookup joins its same-owner message/conversation.
    // Refuse inconsistent message-chat identity instead of retargeting it.
    let mut statement = tx.prepare(
        "SELECT e.conversation_id,c.source,c.account_ref FROM main.workspace_events e
         JOIN main.messages m ON m.user_id=e.user_id AND m.source=e.source
           AND m.message_id=e.message_id AND m.conversation_id=e.conversation_id
         JOIN main.conversations c ON c.user_id=e.user_id AND c.id=e.conversation_id
         WHERE e.user_id=?1 AND e.seq=?2 LIMIT 2",
    )?;
    let mut rows = statement.query(params![stored.owner_id, stored.event_seq])?;
    let row = rows.next()?.ok_or(PolicyConflict)?;
    let (raw, source, account): (String, String, String) = (row.get(0)?, row.get(1)?, row.get(2)?);
    if rows.next()?.is_some() {
        return Err(PolicyConflict);
    }
    drop(rows);
    drop(statement);
    let alias:Option<String>=tx.query_row(
        "SELECT canonical_id FROM main.phone_conversation_aliases WHERE user_id=?1 AND old_id=?2",
        params![stored.owner_id,raw],|r|r.get(0)).optional()?;
    let canonical = alias.unwrap_or(raw);
    let trimmed =
        canonical.trim_matches(|c: char| c.is_whitespace() || matches!(c, '\u{001c}'..='\u{001f}'));
    if canonical.is_empty() || trimmed != canonical || canonical.chars().count() > 128 {
        return Err(PolicyConflict);
    }
    // Legacy rule invalidation resolves once again. Refuse chains rather than
    // use a different event chat for an irreversible eligibility retirement.
    if tx
        .query_row(
            "SELECT 1 FROM main.phone_conversation_aliases WHERE user_id=?1 AND old_id=?2",
            params![stored.owner_id, canonical],
            |r| r.get::<_, i64>(0),
        )
        .optional()?
        .is_some()
    {
        return Err(PolicyConflict);
    }
    let target: Option<(String, String)> = tx
        .query_row(
            "SELECT source,account_ref FROM main.conversations WHERE user_id=?1 AND id=?2",
            params![stored.owner_id, canonical],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    if target.as_ref() != Some(&(source.clone(), account.clone())) {
        return Err(PolicyConflict);
    }
    Ok((canonical, source, account))
}

fn revision(
    tx: &Transaction<'_>,
    owner: &str,
) -> Result<(Option<String>, i64), CompleteFeedbackError> {
    let prior:Option<String>=tx.query_row(
        "SELECT value FROM main.user_preferences WHERE user_id=?1 AND key='workspace_policy_revision'",
        [owner],|r|r.get(0)).optional()?;
    let current = match prior.as_deref().filter(|s| !s.is_empty()) {
        None => 0,
        Some(raw) => raw
            .trim()
            .parse::<i64>()
            .ok()
            .filter(|n| *n >= 0)
            .ok_or(CompleteFeedbackError::PolicyConflict)?,
    };
    Ok((prior, current))
}

pub(super) fn apply_ignore(
    tx: &Transaction<'_>,
    stored: &StoredFeedbackMetadata,
    rule_now: f64,
    revision_now: f64,
) -> Result<(), CompleteFeedbackError> {
    use CompleteFeedbackError::PolicyConflict;
    if stored.label != "ignore_chat" || !rule_now.is_finite() || !revision_now.is_finite() {
        return Err(PolicyConflict);
    }
    let (chat, source, account) = scope(tx, stored)?;
    let owner = &stored.owner_id;
    // Legacy upserts preserve original created_at and existing exclusion
    // source. Verify those fields as well as action/reason/timestamps.
    let rule_created:Option<f64>=tx.query_row(
        "SELECT created_at FROM main.workspace_chat_rules WHERE user_id=?1 AND conversation_id=?2",
        params![owner,chat],|r|r.get(0)).optional()?;
    let exclusion:Option<(String,f64)>=tx.query_row(
        "SELECT source,created_at FROM main.workspace_exclusions WHERE user_id=?1 AND conversation_id=?2",
        params![owner,chat],|r|Ok((r.get(0)?,r.get(1)?))).optional()?;
    let (expected_source, exclusion_created) = exclusion.unwrap_or((source.clone(), rule_now));
    let event_count: i64 = tx.query_row(
        "SELECT COUNT(*) FROM main.workspace_events WHERE user_id=?1 AND conversation_id=?2",
        params![owner, chat],
        |r| r.get(0),
    )?;
    let (_, prior_revision) = revision(tx, owner)?;
    let next = prior_revision.checked_add(1).ok_or(PolicyConflict)?;
    if tx.execute(
        include_str!("workspace_feedback_ignore_rule.sql"),
        params![owner, chat, rule_now],
    )? != 1
        || tx.execute(
            include_str!("workspace_feedback_ignore_exclusion.sql"),
            params![owner, chat, source, rule_now],
        )? != 1
        || i64::try_from(tx.execute(
            include_str!("workspace_feedback_ignore_retire.sql"),
            params![owner, chat],
        )?)
        .ok()
            != Some(event_count)
        || tx.execute(
            include_str!("workspace_feedback_ignore_revision.sql"),
            params![owner, revision_now],
        )? != 1
    {
        return Err(PolicyConflict);
    }
    let rule:(String,String,f64,f64)=tx.query_row(
        "SELECT action,reason,created_at,updated_at FROM main.workspace_chat_rules WHERE user_id=?1 AND conversation_id=?2",
        params![owner,chat],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?)))?;
    let denied:(String,String,f64,f64)=tx.query_row(
        "SELECT source,reason,created_at,updated_at FROM main.workspace_exclusions WHERE user_id=?1 AND conversation_id=?2",
        params![owner,chat],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?)))?;
    let retired:(i64,i64)=tx.query_row(
        "SELECT COUNT(*),COUNT(CASE WHEN eligible=0 THEN 1 END) FROM main.workspace_events WHERE user_id=?1 AND conversation_id=?2",
        params![owner,chat],|r|Ok((r.get(0)?,r.get(1)?)))?;
    let revision_seen:(String,f64)=tx.query_row(
        "SELECT value,updated_at FROM main.user_preferences WHERE user_id=?1 AND key='workspace_policy_revision'",
        [owner],|r|Ok((r.get(0)?,r.get(1)?)))?;
    if rule
        != (
            "ignore".to_owned(),
            REASON.to_owned(),
            rule_created.unwrap_or(rule_now),
            rule_now,
        )
        || denied
            != (
                expected_source,
                REASON.to_owned(),
                exclusion_created,
                rule_now,
            )
        || retired != (event_count, event_count)
        || revision_seen != (next.to_string(), revision_now)
        || scope(tx, stored)? != (chat, source, account)
    {
        return Err(PolicyConflict);
    }
    Ok(())
}
