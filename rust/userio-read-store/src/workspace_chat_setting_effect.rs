//! Execute only the admitted existing MCP workspace.policy.chats.set effect.
//! No new permission, generic policy writer, or active route. The existing
//! mutation legitimately returns its own chat policy metadata; this does not
//! manufacture the independent read capability used by the evaluate route.
use super::{propose,propose_web_settings,ChatSettingProposal, ObservedChat, ProposalError, Step};
use crate::{owner_read_router::project_capability_status, AdmittedOwner};
use rusqlite::{params, Connection, OptionalExtension, Transaction, TransactionBehavior};
use serde_json::{json, Value};

#[derive(Debug)]
pub(crate) enum ChatEffectError {
    Proposal(ProposalError),
    Admission(crate::primary_write_transaction::PrimaryWriteError),
    InvalidRequest,
    SendDisabled,
    RecordChanged,
    UnexpectedReadback,
    Storage(rusqlite::Error),
}
impl From<crate::primary_write_transaction::PrimaryWriteError> for ChatEffectError {
    fn from(error: crate::primary_write_transaction::PrimaryWriteError) -> Self {
        Self::Admission(error)
    }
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

fn observed_revision(tx: &Transaction<'_>, user: &str) -> Result<i64, ChatEffectError> {
    use ChatEffectError::*;
    let revision_sql = include_str!("workspace_exclusion_effect_revision.sql");
    let prior_revision: Option<(String, f64)> = tx
        .query_row(revision_sql, [user], |r| Ok((r.get(0)?, r.get(1)?)))
        .optional()?;
    Ok(match prior_revision {
        None => 0,
        Some((raw, at)) if at.is_finite() => raw
            .parse::<i64>()
            .ok()
            .filter(|n| *n >= 0 && n.to_string() == raw)
            .ok_or(RecordChanged)?,
        _ => return Err(RecordChanged),
    })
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
    let tx = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let result = apply_chat_setting_in_transaction(&tx, owner, observed, args, now, revision_now)?;
    tx.commit()?;
    Ok(result)
}
fn apply_chat_setting_in_transaction(
    tx: &Transaction<'_>,
    owner: &AdmittedOwner<'_>,
    observed: &ObservedChat<'_>,
    args: &Value,
    now: f64,
    revision_now: f64,
) -> Result<Value, ChatEffectError> {
    use ChatEffectError::*;
    let plan = propose(owner, observed, args, now, revision_now)?;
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
    apply_admitted_setting_plan(tx,owner,observed,plan,now,revision_now)
}

fn apply_admitted_setting_plan(
    tx:&Transaction<'_>,owner:&AdmittedOwner<'_>,observed:&ObservedChat<'_>,
    plan:ChatSettingProposal,now:f64,revision_now:f64,
)->Result<Value,ChatEffectError>{
    use ChatEffectError::*;
    if tx.is_autocommit(){return Err(RecordChanged);}
    let user=owner.user_id();
    let canonical =
        alias(tx, user, observed.requested_id)?.unwrap_or_else(|| observed.requested_id.to_owned());
    if canonical != plan.canonical_id || alias(tx, user, &canonical)?.is_some() {
        return Err(RecordChanged);
    }
    let chat = canonical.as_str();
    let before = scope(tx, user, chat)?.ok_or(RecordChanged)?;
    let (source, account, peer, name, kind) = &before;
    if source != &plan.source {
        return Err(RecordChanged);
    }
    let default = default_enabled(tx, user, kind)?;
    if observed
        .default_enabled
        .is_some_and(|stored| stored != default)
    {
        return Err(RecordChanged);
    }
    let revision_sql = include_str!("workspace_exclusion_effect_revision.sql");
    let revision = observed_revision(tx, user)?;
    if revision != plan.prior_revision {
        return Err(RecordChanged);
    }
    let disabled = account_disabled(tx, user, account)?;
    let rule_sql = include_str!("workspace_exclusion_effect_rule.sql");
    let target_sql = include_str!("workspace_exclusion_effect_target.sql");
    let prior_rule = meta(tx, rule_sql, user, chat)?;
    let prior_exclusion = meta(tx, target_sql, user, chat)?;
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
        || meta(tx, rule_sql, user, chat)? != expected_rule
        || meta(tx, target_sql, user, chat)? != expected_exclusion
        || scope(tx, user, chat)?.as_ref() != Some(&before)
        || alias(tx, user, observed.requested_id)?
            .unwrap_or_else(|| observed.requested_id.to_owned())
            != canonical
        || alias(tx, user, chat)?.is_some()
        || default_enabled(tx, user, kind)? != default
        || account_disabled(tx, user, account)? != disabled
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
    Ok(result)
}

pub(crate) fn parse_chat_setting(args: &Value) -> Result<&str, ChatEffectError> {
    let fields = args.as_object().ok_or(ChatEffectError::InvalidRequest)?;
    if fields
        .keys()
        .any(|key| !matches!(key.as_str(), "conversation_id" | "action" | "reason"))
    {
        return Err(ChatEffectError::InvalidRequest);
    }
    let requested = fields
        .get("conversation_id")
        .and_then(Value::as_str)
        .map(|s| {
            s.trim_matches(|c: char| c.is_whitespace() || ('\u{001c}'..='\u{001f}').contains(&c))
        })
        .filter(|s| !s.is_empty() && s.chars().count() <= 128)
        .ok_or(ChatEffectError::InvalidRequest)?;
    let action = fields.get("action").and_then(Value::as_str).map(|s| {
        s.trim_matches(|c: char| c.is_whitespace() || ('\u{001c}'..='\u{001f}').contains(&c))
    });
    if !matches!(action, Some("allow" | "ignore" | "inherit")) {
        return Err(ChatEffectError::InvalidRequest);
    }
    match fields.get("reason") {
        None | Some(Value::Null) => {}
        Some(Value::String(s))
            if s.trim_matches(|c: char| {
                c.is_whitespace() || ('\u{001c}'..='\u{001f}').contains(&c)
            })
            .chars()
            .count()
                <= 500 => {}
        _ => return Err(ChatEffectError::InvalidRequest),
    }
    Ok(requested)
}
fn primary_chat_effect(
    tx: &Transaction<'_>,
    owner: &AdmittedOwner<'_>,
    args: &Value,
    now: f64,
) -> Result<Value, ChatEffectError> {
    let request = parse_chat_setting(args)?;
    let user = owner.user_id();
    let canonical = alias(tx, user, request)?.unwrap_or_else(|| request.to_owned());
    if alias(tx, user, &canonical)?.is_some() {
        return Err(ChatEffectError::RecordChanged);
    }
    let (source, _, _, _, kind) =
        scope(tx, user, &canonical)?.ok_or(ChatEffectError::RecordChanged)?;
    let default = default_enabled(tx, user, &kind)?;
    let revision = observed_revision(tx, user)?;
    // The enclosing real shared operation admission already checked send;
    // observation is from this same held writer, not caller assertions.
    let observed = ObservedChat {
        owner_id: user,
        send_gate: Some(true),
        requested_id: request,
        canonical_id: &canonical,
        terminal_alias_verified: true,
        source: &source,
        default_enabled: Some(default),
        revision: Some(revision),
    };
    apply_chat_setting_in_transaction(tx, owner, &observed, args, now, now)
}
pub(crate) fn apply_primary_stored_chat_setting(
    connection: &mut Connection,
    bearer: &str,
    outer: &crate::private_stored_token::VerifiedStoredToken<'_>,
    inner: &crate::private_stored_token::VerifiedStoredToken<'_>,
    args: &Value,
    clock: impl FnMut() -> f64,
) -> Result<Value, ChatEffectError> {
    parse_chat_setting(args)?;
    crate::primary_write_transaction::execute_stored_write(
        connection,
        bearer,
        outer,
        inner,
        crate::primary_write_transaction::PrimaryWriteOperation::PolicyChatSet,
        clock,
        |tx, owner, now| primary_chat_effect(tx, owner, args, now),
    )
}
pub(crate) fn apply_primary_configured_chat_setting(
    connection: &mut Connection,
    policy: &crate::auth_startup_config::SelectedAuthStartup,
    authorization: &str,
    store: &crate::ReadStore,
    outer: &crate::configured_owner_principal::VerifiedConfiguredOwner<'_>,
    inner: &crate::configured_owner_principal::VerifiedConfiguredOwner<'_>,
    args: &Value,
    clock: impl FnMut() -> f64,
) -> Result<Value, ChatEffectError> {
    parse_chat_setting(args)?;
    crate::primary_write_transaction::execute_configured_write(
        connection,
        policy,
        authorization,
        store,
        outer,
        inner,
        crate::primary_write_transaction::PrimaryWriteOperation::PolicyChatSet,
        clock,
        |tx, owner, now| primary_chat_effect(tx, owner, args, now),
    )
}

// Exact persisted local settings receipt, no read capability witness.
#[derive(Debug,PartialEq)]
struct WebEvidence{
    canonical:String,scope:Scope,rule:Option<Metadata>,exclusion:Option<Metadata>,revision:Option<(String,f64)>,
    default:bool,disabled:bool,events:(i64,i64),
}
fn web_evidence(tx:&Transaction<'_>,owner:&AdmittedOwner<'_>,requested:&str)->Result<WebEvidence,ChatEffectError>{
    let user=owner.user_id();
    let canonical=alias(tx,user,requested)?.unwrap_or_else(||requested.to_owned());
    if alias(tx,user,&canonical)?.is_some(){return Err(ChatEffectError::RecordChanged);}
    let selected=scope(tx,user,&canonical)?.ok_or(ChatEffectError::RecordChanged)?;
    let rule=meta(tx,include_str!("workspace_exclusion_effect_rule.sql"),user,&canonical)?;
    let exclusion=meta(tx,include_str!("workspace_exclusion_effect_target.sql"),user,&canonical)?;
    let revision=tx.query_row(include_str!("workspace_exclusion_effect_revision.sql"),[user],|r|Ok((r.get(0)?,r.get(1)?))).optional()?;
    let default=default_enabled(tx,user,&selected.4)?;
    let disabled=account_disabled(tx,user,&selected.1)?;
    let events=tx.query_row("SELECT COUNT(*),COALESCE(SUM(CASE WHEN eligible!=0 THEN 1 ELSE 0 END),0)
        FROM main.workspace_events WHERE user_id=?1 COLLATE BINARY AND conversation_id=?2 COLLATE BINARY",params![user,canonical],
        |r|Ok((r.get(0)?,r.get(1)?)))?;
    Ok(WebEvidence{canonical,scope:selected,rule,exclusion,revision,default,disabled,events})
}
pub(crate) struct StagedWebAnalysis{
    owner:String,requested:String,expected:WebEvidence,body:Value,writer:usize,reader:usize,
}
impl StagedWebAnalysis{
    fn verify(&self,tx:&Transaction<'_>,owner:&AdmittedOwner<'_>)->Result<(),ChatEffectError>{
        if self.owner!=owner.user_id()||web_evidence(tx,owner,&self.requested)?!=self.expected{return Err(ChatEffectError::UnexpectedReadback);}
        Ok(())
    }
    pub(crate) fn verify_committed(self,writer:&Connection,reader:&Connection,owner:&AdmittedOwner<'_>)->Result<Value,ChatEffectError>{
        if !writer.is_autocommit()||!reader.is_autocommit()||self.writer!=writer as *const Connection as usize||
            self.reader!=reader as *const Connection as usize{return Err(ChatEffectError::UnexpectedReadback);}
        let w=writer.unchecked_transaction()?;self.verify(&w,owner)?;w.commit()?;
        let r=reader.unchecked_transaction()?;self.verify(&r,owner)?;r.commit()?;
        Ok(self.body)
    }
}
/// Real local SPA settings POST. The existing MCP variant still requires send;
/// this route's legacy admission is the actual direct authenticated writer,
/// not a fabricated MCP send/read grant. Only its boolean and fixed reason
/// enter the existing shared scoped rule/exclusion/retirement/revision effect.
pub(crate) fn stage_web_analysis_policy(tx:&Transaction<'_>,reader:&Connection,owner:&AdmittedOwner<'_>,
    raw_id:&str,enabled:bool,now:f64)->Result<StagedWebAnalysis,ChatEffectError>{
    let requested=raw_id.trim_matches(|c:char|c.is_whitespace()||matches!(c,'\u{001c}'..='\u{001f}'));
    if tx.is_autocommit()||requested.is_empty()||requested.chars().count()>128{return Err(ChatEffectError::InvalidRequest);}
    let before=web_evidence(tx,owner,requested)?;
    let revision=observed_revision(tx,owner.user_id())?;
    let observed=ObservedChat{owner_id:owner.user_id(),send_gate:None,requested_id:requested,
        canonical_id:&before.canonical,terminal_alias_verified:true,source:&before.scope.0,
        default_enabled:Some(before.default),revision:Some(revision)};
    let args=json!({"conversation_id":requested,"action":if enabled{"allow"}else{"ignore"},
        "reason":"Владелец изменил настройку «Разбирать секретарём» в UserIO."});
    let plan=propose_web_settings(owner,&observed,&args,now,now)?;
    let result=apply_admitted_setting_plan(tx,owner,&observed,plan,now,now)?;
    let expected=web_evidence(tx,owner,requested)?;
    if expected.events.0!=before.events.0||expected.events.1!=(if enabled{before.events.1}else{0}){
        return Err(ChatEffectError::UnexpectedReadback);
    }
    let body=json!({"analysis_policy":result["chat"]});
    let staged=StagedWebAnalysis{owner:owner.user_id().to_owned(),requested:requested.to_owned(),expected,body,
        writer:&**tx as *const Connection as usize,reader:reader as *const Connection as usize};
    staged.verify(tx,owner)?;
    Ok(staged)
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
    fn actual_web_policy_without_read_send_retires_and_never_resurrects(){
        use std::{fs,path::PathBuf,sync::atomic::{AtomicU64,Ordering}};
        struct Fixture(PathBuf);impl Drop for Fixture{fn drop(&mut self){let _=fs::remove_dir_all(&self.0);}}
        static N:AtomicU64=AtomicU64::new(0);
        let fixture=Fixture(std::env::temp_dir().join(format!("userio-web-analysis-policy-{}-{}",std::process::id(),N.fetch_add(1,Ordering::Relaxed))));
        fs::create_dir(&fixture.0).unwrap();
        let path=fixture.0.join("fixture.sqlite3");
        let mut writer=Connection::open(&path).unwrap();
        writer.execute_batch(include_str!("../fixtures/workspace_chat_setting_effect.sql")).unwrap();
        writer.execute_batch("UPDATE user_preferences SET value='0' WHERE user_id='a' AND key='capability:send';
          INSERT INTO user_preferences VALUES('a','capability:read','0',1)").unwrap();
        let reader=Connection::open_with_flags(&path,rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
        let owner=AdmittedOwner::from_admission("a").unwrap();
        let run=|writer:&mut Connection,enabled:bool,now:f64|{
            let tx=writer.transaction_with_behavior(TransactionBehavior::Immediate).unwrap();
            let staged=stage_web_analysis_policy(&tx,&reader,&owner,"alias",enabled,now)?;
            tx.commit()?;staged.verify_committed(writer,&reader,&owner)
        };
        let denied=run(&mut writer,false,10.).unwrap();
        assert_eq!(denied["analysis_policy"]["allowed"],false);
        assert_eq!(denied["analysis_policy"]["policy_revision"],1);
        let allowed=run(&mut writer,true,11.).unwrap();
        assert_eq!(allowed["analysis_policy"]["action"],"allow");
        assert_eq!(allowed["analysis_policy"]["allowed"],false); // account AI preference still denies
        assert_eq!(allowed["analysis_policy"]["policy_revision"],2);
        let retired:i64=reader.query_row("SELECT COALESCE(SUM(eligible),0) FROM workspace_events WHERE user_id='a' AND conversation_id='chat'",[],|r|r.get(0)).unwrap();
        assert_eq!(retired,0);
        let foreign:i64=reader.query_row("SELECT eligible FROM workspace_events WHERE user_id='b' AND conversation_id='chat'",[],|r|r.get(0)).unwrap();
        assert_eq!(foreign,1);
        let direct:i64=reader.query_row("SELECT eligible FROM workspace_events WHERE user_id='a' AND conversation_id='direct'",[],|r|r.get(0)).unwrap();
        assert_eq!(direct,1);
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
