//! Execute only the admitted existing MCP workspace.policy.chats.set effect.
//! No new permission, generic policy writer, or active route. The existing
//! mutation legitimately returns its own chat policy metadata; this does not
//! manufacture the independent read capability used by the evaluate route.
use super::{propose, ObservedChat, ProposalError, Step};
use crate::{owner_read_router::project_capability_status, AdmittedOwner};
use rusqlite::{params, Connection, OptionalExtension, Transaction, TransactionBehavior};
use serde_json::{json, Value};

#[derive(Debug)]
pub(crate) enum ChatEffectError {
    Proposal(ProposalError),
    SendDisabled,
    RecordChanged,
    UnexpectedReadback,
    Storage(rusqlite::Error),
}
impl From<rusqlite::Error> for ChatEffectError {
    fn from(error: rusqlite::Error) -> Self {
        Self::Storage(error)
    }
}
impl From<ProposalError> for ChatEffectError {
    fn from(error: ProposalError) -> Self {
        Self::Proposal(error)
    }
}

type Metadata = (String, String, f64, f64);
type Scope = (String, String, String, String, String);

fn meta(
    tx: &Transaction<'_>,
    sql: &str,
    owner: &str,
    chat: &str,
) -> Result<Option<Metadata>, ChatEffectError> {
    let value: Option<Metadata> = tx
        .query_row(sql, params![owner, chat], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
        })
        .optional()?;
    if value
        .as_ref()
        .is_some_and(|r| !r.2.is_finite() || !r.3.is_finite())
    {
        return Err(ChatEffectError::UnexpectedReadback);
    }
    Ok(value)
}
fn scope(tx: &Transaction<'_>, owner: &str, chat: &str) -> Result<Option<Scope>, ChatEffectError> {
    Ok(tx
        .query_row(
            include_str!("workspace_chat_setting_effect_scope.sql"),
            params![owner, chat],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
        )
        .optional()?)
}
fn alias(tx: &Transaction<'_>, owner: &str, chat: &str) -> Result<Option<String>, ChatEffectError> {
    Ok(tx
        .query_row(
            include_str!("conversation_delete_local_alias.sql"),
            params![owner, chat],
            |r| r.get(0),
        )
        .optional()?)
}
fn default_enabled(tx: &Transaction<'_>, owner: &str, kind: &str) -> Result<bool, ChatEffectError> {
    if !matches!(
        kind,
        "direct" | "group" | "channel" | "unknown" | "telegram_bot"
    ) {
        return Err(ChatEffectError::RecordChanged);
    }
    Ok(tx
        .query_row(
            include_str!("workspace_chat_setting_effect_default.sql"),
            params![owner, kind],
            |r| Ok(r.get::<_, i64>(0)? != 0),
        )
        .optional()?
        .unwrap_or(kind == "direct"))
}
fn account_disabled(
    tx: &Transaction<'_>,
    owner: &str,
    account: &str,
) -> Result<bool, ChatEffectError> {
    if account.is_empty() {
        return Ok(false);
    }
    let stored: Option<String> = tx
        .query_row(
            include_str!("workspace_chat_setting_effect_account.sql"),
            params![owner, format!("ai_disabled_account:{account}")],
            |r| r.get(0),
        )
        .optional()?;
    Ok(stored.as_deref() == Some("1"))
}

/// Recheck selected chat scope, prior policy revision and the legacy send
/// gate under the transaction that owns rule, exclusion, retirement, and
/// revision changes. Return the exact existing mutation metadata only after
/// all readback and successful commit.
pub(crate) fn apply_chat_setting(
    connection: &mut Connection,
    owner: &AdmittedOwner<'_>,
    observed: &ObservedChat<'_>,
    args: &Value,
    now: f64,
    revision_now: f64,
) -> Result<Value, ChatEffectError> {
    use ChatEffectError::*;
    let plan = propose(owner, observed, args, now, revision_now)?;
    let tx = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let user = owner.user_id();
    let send: Option<String> = tx
        .query_row(
            include_str!("owner_send_preference_value.sql"),
            [user],
            |r| r.get(0),
        )
        .optional()?;
    if !project_capability_status(send.as_deref()) {
        return Err(SendDisabled);
    }
    let canonical = alias(&tx, user, observed.requested_id)?
        .unwrap_or_else(|| observed.requested_id.to_owned());
    if canonical != plan.canonical_id || alias(&tx, user, &canonical)?.is_some() {
        return Err(RecordChanged);
    }
    let chat = canonical.as_str();
    let before = scope(&tx, user, chat)?.ok_or(RecordChanged)?;
    let (source, account, peer, name, kind) = &before;
    if source != &plan.source {
        return Err(RecordChanged);
    }
    let default = default_enabled(&tx, user, kind)?;
    if observed
        .default_enabled
        .is_some_and(|stored| stored != default)
    {
        return Err(RecordChanged);
    }
    let revision_sql = include_str!("workspace_exclusion_effect_revision.sql");
    let prior_revision: Option<(String, f64)> = tx
        .query_row(revision_sql, [user], |r| Ok((r.get(0)?, r.get(1)?)))
        .optional()?;
    let revision = match prior_revision {
        None => 0,
        Some((raw, at)) if at.is_finite() => raw
            .parse::<i64>()
            .ok()
            .filter(|n| *n >= 0 && n.to_string() == raw)
            .ok_or(RecordChanged)?,
        _ => return Err(RecordChanged),
    };
    if revision != plan.prior_revision {
        return Err(RecordChanged);
    }
    let disabled = account_disabled(&tx, user, account)?;
    let rule_sql = include_str!("workspace_exclusion_effect_rule.sql");
    let target_sql = include_str!("workspace_exclusion_effect_target.sql");
    let prior_rule = meta(&tx, rule_sql, user, chat)?;
    let prior_exclusion = meta(&tx, target_sql, user, chat)?;
    let expected_rule = if plan.action == "inherit" {
        None
    } else {
        Some((
            plan.action.clone(),
            plan.reason.clone(),
            prior_rule.as_ref().map(|r| r.2).unwrap_or(now),
            now,
        ))
    };
    let expected_exclusion = if plan.action == "ignore" {
        // Unlike exclusions.add, the legacy chats.set conflict path retains
        // the exclusion's original source as well as its creation timestamp.
        Some((
            prior_exclusion
                .as_ref()
                .map(|r| r.0.clone())
                .unwrap_or_else(|| source.clone()),
            plan.reason.clone(),
            prior_exclusion.as_ref().map(|r| r.2).unwrap_or(now),
            now,
        ))
    } else {
        None
    };
    for step in &plan.steps {
        match step {
            Step::DeleteRule => {
                if tx.execute(step.sql(), params![user, chat])? != prior_rule.is_some() as usize {
                    return Err(UnexpectedReadback);
                }
            }
            Step::DeleteExclusion => {
                if tx.execute(step.sql(), params![user, chat])?
                    != prior_exclusion.is_some() as usize
                {
                    return Err(UnexpectedReadback);
                }
            }
            Step::UpsertRule => {
                if tx.execute(
                    step.sql(),
                    params![user, chat, plan.action, plan.reason, now, now],
                )? != 1
                {
                    return Err(UnexpectedReadback);
                }
            }
            Step::UpsertExclusion => {
                if tx.execute(
                    step.sql(),
                    params![user, chat, source, plan.reason, now, now],
                )? != 1
                {
                    return Err(UnexpectedReadback);
                }
            }
            Step::Retire => {
                tx.execute(step.sql(), params![user, chat])?;
            }
            Step::Bump => {
                if tx.execute(step.sql(), params![user, revision_now])? != 1 {
                    return Err(UnexpectedReadback);
                }
            }
        }
    }
    let final_revision: Option<(String, f64)> = tx
        .query_row(revision_sql, [user], |r| Ok((r.get(0)?, r.get(1)?)))
        .optional()?;
    if final_revision != Some((plan.next_revision.to_string(), revision_now))
        || meta(&tx, rule_sql, user, chat)? != expected_rule
        || meta(&tx, target_sql, user, chat)? != expected_exclusion
        || scope(&tx, user, chat)?.as_ref() != Some(&before)
        || alias(&tx, user, observed.requested_id)?
            .unwrap_or_else(|| observed.requested_id.to_owned())
            != canonical
        || alias(&tx, user, chat)?.is_some()
        || default_enabled(&tx, user, kind)? != default
        || account_disabled(&tx, user, account)? != disabled
    {
        return Err(UnexpectedReadback);
    }
    if plan.steps.contains(&Step::Retire)
        && tx
            .query_row(
                include_str!("workspace_exclusion_effect_remaining_eligible.sql"),
                params![user, chat],
                |_| Ok(()),
            )
            .optional()?
            .is_some()
    {
        return Err(UnexpectedReadback);
    }
    // Same evaluate_workspace_chat response for this exact just-mutated chat.
    // The existing account-disabled preference remains a hard deny even for
    // "allow". This receipt never grants actual AI authorization.
    let allowed = !disabled && (plan.action == "allow" || (plan.action == "inherit" && default));
    let reason = if plan.action == "inherit" {
        ""
    } else {
        plan.reason.as_str()
    };
    let result = json!({"ok":true,"chat":{"conversation_id":chat,"source":source,"account_ref":account,
        "peer_id":peer,"chat_name":name,"conversation_kind":kind,"action":plan.action,
        "reason":reason,"allowed":allowed,"account_ai_disabled":disabled,
        "effective_action":if allowed{"allow"}else{"ignore"},"policy_revision":plan.next_revision}});
    tx.commit()?;
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn fixture() -> Connection {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(include_str!(
            "../fixtures/workspace_chat_setting_effect.sql"
        ))
        .unwrap();
        db
    }
    fn obs<'a>(
        requested: &'a str,
        canonical: &'a str,
        source: &'a str,
        default: bool,
        revision: i64,
    ) -> ObservedChat<'a> {
        ObservedChat {
            owner_id: "a",
            send_gate: Some(true),
            requested_id: requested,
            canonical_id: canonical,
            terminal_alias_verified: true,
            source,
            default_enabled: Some(default),
            revision: Some(revision),
        }
    }
    #[test]
    fn actual_primary_chat_rule_uses_stored_owner_and_revision_readback() {
        let setup = || {
            let db = fixture();
            db.execute_batch("CREATE TABLE users(id TEXT PRIMARY KEY,username TEXT NOT NULL,role TEXT NOT NULL);
                INSERT INTO users VALUES('a','fixture','owner'),('b','foreign','user');
                CREATE TABLE api_tokens(id TEXT PRIMARY KEY,user_id TEXT NOT NULL,token_hash BLOB UNIQUE NOT NULL,revoked_at REAL,kind TEXT NOT NULL,token_type TEXT NOT NULL,expires_at REAL,scope TEXT,account_refs TEXT);
                INSERT INTO conversations VALUES('b','foreign-only','phone','account','p','Foreign','group',1);").unwrap();
            for (id, bearer, owner, scope) in [
                ("full", "synthetic-full", "a", "full_access"),
                ("ro", "synthetic-ro", "a", "read_only"),
                ("foreign", "synthetic-foreign", "b", "full_access"),
            ] {
                db.execute("INSERT INTO api_tokens(id,user_id,token_hash,kind,token_type,scope,expires_at) VALUES(?1,?2,?3,'personal','access',?4,50)",
                params![id,owner,crate::private_token_digest::credential_digest(bearer).as_slice(),scope]).unwrap();
            }
            db
        };
        let read = setup();
        let outer = crate::private_stored_token::match_stored_bearer(&read, "synthetic-full", 10.)
            .unwrap()
            .unwrap();
        let inner = crate::private_stored_token::match_stored_bearer(&read, "synthetic-full", 10.)
            .unwrap()
            .unwrap();
        let ro = crate::private_stored_token::match_stored_bearer(&read, "synthetic-ro", 10.)
            .unwrap()
            .unwrap();
        let mut writer = setup();
        let args = json!({"conversation_id":"alias","action":"ignore","reason":"new"});
        assert!(apply_primary_stored_chat_setting(
            &mut writer,
            "synthetic-ro",
            &ro,
            &ro,
            &args,
            || 10.
        )
        .is_err());
        assert!(apply_primary_stored_chat_setting(
            &mut writer,
            "synthetic-foreign",
            &outer,
            &inner,
            &args,
            || 10.
        )
        .is_err());
        assert!(apply_primary_stored_chat_setting(
            &mut writer,
            "synthetic-full",
            &outer,
            &inner,
            &json!({"conversation_id":"foreign-only","action":"ignore"}),
            || 10.
        )
        .is_err());
        writer
            .execute_batch(
                "UPDATE user_preferences SET value='0' WHERE user_id='a' AND key='capability:send'",
            )
            .unwrap();
        assert!(apply_primary_stored_chat_setting(
            &mut writer,
            "synthetic-full",
            &outer,
            &inner,
            &args,
            || 10.
        )
        .is_err());
        writer
            .execute_batch(
                "UPDATE user_preferences SET value='1' WHERE user_id='a' AND key='capability:send'",
            )
            .unwrap();
        let reply = apply_primary_stored_chat_setting(
            &mut writer,
            "synthetic-full",
            &outer,
            &inner,
            &args,
            || 10.,
        )
        .unwrap();
        assert_eq!(reply["chat"]["conversation_id"], "chat");
        assert_eq!(reply["chat"]["policy_revision"], 1);
        assert_eq!(reply["chat"]["action"], "ignore");
        assert_eq!(writer.query_row("SELECT sum(eligible) FROM workspace_events WHERE user_id='a' AND conversation_id='chat'",[],|r|r.get::<_,i64>(0)).unwrap(),0);
        assert_eq!(
            writer
                .query_row(
                    "SELECT sum(eligible) FROM workspace_events WHERE user_id='b'",
                    [],
                    |r| r.get::<_, i64>(0)
                )
                .unwrap(),
            1
        );
        let reply = apply_primary_stored_chat_setting(
            &mut writer,
            "synthetic-full",
            &outer,
            &inner,
            &json!({"conversation_id":"chat","action":"allow"}),
            || 11.,
        )
        .unwrap();
        assert_eq!(reply["chat"]["policy_revision"], 2);
        assert_eq!(reply["chat"]["allowed"], false);
        writer.execute_batch("CREATE TRIGGER sabotage AFTER UPDATE ON workspace_chat_rules WHEN NEW.user_id='a' BEGIN UPDATE workspace_chat_rules SET reason='wrong' WHERE user_id=NEW.user_id AND conversation_id=NEW.conversation_id; END;").unwrap();
        assert!(apply_primary_stored_chat_setting(
            &mut writer,
            "synthetic-full",
            &outer,
            &inner,
            &args,
            || 12.
        )
        .is_err());
        assert_eq!(writer.query_row("SELECT action FROM workspace_chat_rules WHERE user_id='a' AND conversation_id='chat'",[],|r|r.get::<_,String>(0)).unwrap(),"allow");
        assert_eq!(
            writer
                .query_row(
                    include_str!("workspace_exclusion_effect_revision.sql"),
                    ["a"],
                    |r| r.get::<_, String>(0)
                )
                .unwrap(),
            "2"
        );
    }

    #[test]
    fn ignore_alias_preserves_exclusion_source_then_allow_stays_disabled() {
        let mut db = fixture();
        let owner = AdmittedOwner::from_admission("a").unwrap();
        let ignored = apply_chat_setting(
            &mut db,
            &owner,
            &obs("alias", "chat", "phone", false, 0),
            &json!({"conversation_id":"alias","action":"ignore","reason":"new"}),
            10.,
            10.,
        )
        .unwrap();
        assert_eq!(ignored["chat"]["action"], "ignore");
        assert_eq!(db.query_row("SELECT source FROM workspace_exclusions WHERE user_id='a' AND conversation_id='chat'",[],|r|r.get::<_,String>(0)).unwrap(),"old-source");
        let allowed = apply_chat_setting(
            &mut db,
            &owner,
            &obs("chat", "chat", "phone", false, 1),
            &json!({"conversation_id":"chat","action":"allow"}),
            11.,
            11.,
        )
        .unwrap();
        assert_eq!(allowed["chat"]["allowed"], false);
        assert_eq!(allowed["chat"]["account_ai_disabled"], true);
        assert_eq!(db.query_row("SELECT sum(eligible) FROM workspace_events WHERE user_id='a' AND conversation_id='chat'",[],|r|r.get::<_,i64>(0)).unwrap(),0);
        assert_eq!(
            db.query_row(
                "SELECT sum(eligible) FROM workspace_events WHERE user_id='b'",
                [],
                |r| r.get::<_, i64>(0)
            )
            .unwrap(),
            1
        );
    }
    #[test]
    fn inherit_denied_retires_but_direct_default_does_not() {
        let mut db = fixture();
        let owner = AdmittedOwner::from_admission("a").unwrap();
        for (chat, source, default, rev) in
            [("chat", "phone", false, 0), ("direct", "telegram", true, 1)]
        {
            let result = apply_chat_setting(
                &mut db,
                &owner,
                &obs(chat, chat, source, default, rev),
                &json!({"conversation_id":chat,"action":"inherit"}),
                10.,
                10.,
            )
            .unwrap();
            assert_eq!(result["chat"]["allowed"], default);
        }
        assert_eq!(db.query_row("SELECT sum(eligible) FROM workspace_events WHERE user_id='a' AND conversation_id='direct'",[],|r|r.get::<_,i64>(0)).unwrap(),1);
    }
    #[test]
    fn stale_and_trigger_failure_roll_back() {
        let mut db = fixture();
        let owner = AdmittedOwner::from_admission("a").unwrap();
        let args = json!({"conversation_id":"chat","action":"ignore"});
        assert!(matches!(
            apply_chat_setting(
                &mut db,
                &owner,
                &obs("chat", "chat", "phone", false, 9),
                &args,
                10.,
                10.
            ),
            Err(ChatEffectError::RecordChanged)
        ));
        db.execute_batch("CREATE TRIGGER sabotage BEFORE UPDATE ON workspace_events BEGIN SELECT RAISE(IGNORE); END").unwrap();
        assert!(matches!(
            apply_chat_setting(
                &mut db,
                &owner,
                &obs("chat", "chat", "phone", false, 0),
                &args,
                10.,
                10.
            ),
            Err(ChatEffectError::UnexpectedReadback)
        ));
        assert_eq!(db.query_row("SELECT action FROM workspace_chat_rules WHERE user_id='a' AND conversation_id='chat'",[],|r|r.get::<_,String>(0)).unwrap(),"allow");
    }
}
