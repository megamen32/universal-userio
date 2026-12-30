//! Internal read-only construction of the trusted workspace policy snapshot.
//! The caller already admitted the owner/list request. This does not read
//! credentials, establish a principal, grant access, or perform policy/AI
//! actions. No live composition or public route is supplied here.
use crate::{
    conversations::ConversationListRow,
    workspace_chat_policy::{
        project_workspace_policy, ConversationKind, ExplicitRule, LegacyExclusion, PolicyAction,
        ReadCapabilityFact, VerifiedWorkspacePolicyFacts, WorkspacePolicyScope,
        WorkspaceProjectionError,
    },
    AdmittedOwner, ReadStore,
};
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::Value;

#[derive(Debug)]
pub(crate) enum WorkspacePolicyReadError {
    Projection(WorkspaceProjectionError),
    ConversationNotFound,
    InvalidStoredFacts,
    Storage(rusqlite::Error),
}

impl From<rusqlite::Error> for WorkspacePolicyReadError {
    fn from(error: rusqlite::Error) -> Self {
        Self::Storage(error)
    }
}
impl From<WorkspaceProjectionError> for WorkspacePolicyReadError {
    fn from(error: WorkspaceProjectionError) -> Self {
        Self::Projection(error)
    }
}

struct StoredScope {
    id: String,
    source: String,
    account_ref: String,
    peer_id: String,
    chat_name: String,
    kind: String,
    rule_id: Option<String>,
    rule_action: Option<String>,
    rule_reason: Option<String>,
    excluded_id: Option<String>,
    excluded_reason: Option<String>,
}

fn kind(value: &str) -> Result<ConversationKind, WorkspacePolicyReadError> {
    Ok(match value {
        "direct" => ConversationKind::Direct,
        "group" => ConversationKind::Group,
        "channel" => ConversationKind::Channel,
        "unknown" => ConversationKind::Unknown,
        "telegram_bot" => ConversationKind::TelegramBot,
        _ => return Err(WorkspacePolicyReadError::InvalidStoredFacts),
    })
}

fn action(value: &str) -> Result<PolicyAction, WorkspacePolicyReadError> {
    Ok(match value {
        "allow" => PolicyAction::Allow,
        "ignore" => PolicyAction::Ignore,
        "inherit" => PolicyAction::Inherit,
        _ => return Err(WorkspacePolicyReadError::InvalidStoredFacts),
    })
}

/// The actual revision is ordinary SQLite-generated integer text. Absent or
/// empty preserves Python's default zero; invalid/out-of-range/negative
/// legacy corruption is refused instead of coercing a new policy revision.
fn policy_revision(value: Option<&str>) -> Result<i64, WorkspacePolicyReadError> {
    let Some(value) = value.filter(|v| !v.is_empty()) else {
        return Ok(0);
    };
    value
        .trim()
        .parse::<i64>()
        .ok()
        .filter(|number| *number >= 0)
        .ok_or(WorkspacePolicyReadError::InvalidStoredFacts)
}

fn preference(
    db: &Connection,
    owner: &str,
    key: &str,
) -> Result<Option<String>, WorkspacePolicyReadError> {
    Ok(db
        .query_row(
            "SELECT value FROM user_preferences WHERE user_id=?1 AND key=?2",
            params![owner, key],
            |r| r.get(0),
        )
        .optional()?)
}

impl ReadStore {
    /// Complete one existing owner-list analysis_policy response from an
    /// authoritative canonical row and *already* verified read fact. Missing
    /// facts/schema or a changed row fail closed; no alias fallback or lookup
    /// beyond the admitted owner. All SELECTs share a single read snapshot.
    pub(crate) fn workspace_policy_for_list_row(
        &self,
        owner: &AdmittedOwner<'_>,
        row: &ConversationListRow,
        read: ReadCapabilityFact,
    ) -> Result<Value, WorkspacePolicyReadError> {
        match read {
            ReadCapabilityFact::Enabled => (),
            ReadCapabilityFact::Disabled => {
                return Err(WorkspaceProjectionError::ReadCapabilityDisabled.into())
            }
            ReadCapabilityFact::Unverified => {
                return Err(WorkspaceProjectionError::ReadCapabilityUnverified.into())
            }
        }
        let snapshot = self.connection.unchecked_transaction()?;
        let result = read_snapshot(&snapshot, owner, row, read)?;
        snapshot.commit()?;
        Ok(result)
    }
}

fn read_snapshot(
    db: &Connection,
    owner: &AdmittedOwner<'_>,
    row: &ConversationListRow,
    read: ReadCapabilityFact,
) -> Result<Value, WorkspacePolicyReadError> {
    let uid = owner.user_id();
    // Exactly the existing workspace_chat_rules joins, narrowed to the
    // canonical row already selected by conversations(): no alias resolution
    // here can change the identity selected by the admitted list.
    let stored = db
        .query_row(
            "SELECT c.id,c.source,c.account_ref,c.peer_id,c.sender,c.conversation_kind,
                r.conversation_id,r.action,r.reason,x.conversation_id,x.reason
         FROM conversations c LEFT JOIN workspace_chat_rules r
           ON r.user_id=c.user_id AND r.conversation_id=c.id
         LEFT JOIN workspace_exclusions x
           ON x.user_id=c.user_id AND x.conversation_id=c.id
         WHERE c.user_id=?1 AND c.id=?2 AND NOT EXISTS (
           SELECT 1 FROM phone_conversation_aliases a WHERE a.user_id=c.user_id AND a.old_id=c.id)",
            params![uid, row.id],
            |r| {
                Ok(StoredScope {
                    id: r.get(0)?,
                    source: r.get(1)?,
                    account_ref: r.get(2)?,
                    peer_id: r.get(3)?,
                    chat_name: r.get(4)?,
                    kind: r.get(5)?,
                    rule_id: r.get(6)?,
                    rule_action: r.get(7)?,
                    rule_reason: r.get(8)?,
                    excluded_id: r.get(9)?,
                    excluded_reason: r.get(10)?,
                })
            },
        )
        .optional()?
        .ok_or(WorkspacePolicyReadError::ConversationNotFound)?;
    if stored.id != row.id
        || stored.source != row.source
        || stored.account_ref != row.account_ref
        || stored.peer_id != row.peer_id
        || stored.chat_name != row.sender
    {
        return Err(WorkspaceProjectionError::ScopeMismatch.into());
    }
    let kind = kind(&stored.kind)?;
    let explicit_rule = match (&stored.rule_id, &stored.rule_action) {
        (Some(id), Some(raw)) if id == &row.id => Some(ExplicitRule {
            action: action(raw)?,
            reason: stored.rule_reason.as_deref(),
        }),
        (None, None) if stored.rule_reason.is_none() => None,
        _ => return Err(WorkspacePolicyReadError::InvalidStoredFacts),
    };
    let exclusion = match &stored.excluded_id {
        Some(id) if id == &row.id => Some(LegacyExclusion {
            reason: stored.excluded_reason.as_deref(),
        }),
        None if stored.excluded_reason.is_none() => None,
        _ => return Err(WorkspacePolicyReadError::InvalidStoredFacts),
    };

    // Preserve the old operation order (stored row, owner defaults/revision,
    // account preference), but reuse one snapshot instead of repeatedly
    // reading policy between two independent Python evaluations. Only the
    // selected kind's default is used by the legacy projection.
    let default_override: Option<bool> = db.query_row(
        "SELECT enabled FROM workspace_policy_defaults WHERE user_id=?1 AND conversation_kind=?2",
        params![uid, stored.kind],
        |r| Ok(r.get::<_, i64>(0)? != 0),
    ).optional()?;
    let revision = policy_revision(preference(db, uid, "workspace_policy_revision")?.as_deref())?;
    let account_pref_is_one = if stored.account_ref.is_empty() {
        false
    } else {
        preference(
            db,
            uid,
            &format!("ai_disabled_account:{}", stored.account_ref),
        )?
        .as_deref()
            == Some("1")
    };
    let facts = VerifiedWorkspacePolicyFacts {
        scope: WorkspacePolicyScope {
            owner: uid,
            conversation_id: &stored.id,
            source: &stored.source,
            account_ref: &stored.account_ref,
            peer_id: &stored.peer_id,
            chat_name: &stored.chat_name,
        },
        read,
        kind,
        explicit_rule,
        exclusion,
        default_override,
        account_pref_is_one,
        revision,
    };
    Ok(project_workspace_policy(owner, row, facts)?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn row(account: &str) -> ConversationListRow {
        ConversationListRow {
            id: "fixture-chat".into(),
            source: "telegram".into(),
            sender: "Fixture chat".into(),
            identity_id: None,
            updated_at: 12.0,
            account_ref: account.into(),
            peer_id: "fixture-peer".into(),
            preview: None,
            last_at: None,
            unread_count: 0,
            unread_source: "local_mirror".into(),
            unread_observed_at: None,
            display_name: None,
            account_last_at: None,
        }
    }

    fn fixture(case: &Value) -> Connection {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(include_str!("../tests/fixtures/workspace_chat_policy.sql"))
            .unwrap();
        let kind = case["kind"].as_str().unwrap();
        let account = case["account_ref"].as_str().unwrap();
        for (owner, peer, sender, updated) in [
            ("fixture-owner", "fixture-peer", "Fixture chat", 12.0),
            ("foreign-owner", "foreign-peer", "Foreign chat", 999.0),
        ] {
            db.execute(
                "INSERT INTO conversations VALUES (?,?,?,?,?,?,?,?)",
                params![
                    owner,
                    "fixture-chat",
                    "telegram",
                    account,
                    peer,
                    sender,
                    kind,
                    updated
                ],
            )
            .unwrap();
        }
        db.execute(
            "INSERT INTO workspace_chat_rules VALUES (?,?,?,?)",
            params!["foreign-owner", "fixture-chat", "ignore", "foreign rule"],
        )
        .unwrap();
        db.execute(
            "INSERT INTO workspace_policy_defaults VALUES (?,?,?)",
            params!["foreign-owner", kind, 1],
        )
        .unwrap();
        db.execute(
            "INSERT INTO user_preferences VALUES (?,?,?,?)",
            params!["foreign-owner", "workspace_policy_revision", "999", 0],
        )
        .unwrap();
        if !case["rule"].is_null() {
            db.execute(
                "INSERT INTO workspace_chat_rules VALUES (?,?,?,?)",
                params![
                    "fixture-owner",
                    "fixture-chat",
                    case["rule"]["action"].as_str().unwrap(),
                    case["rule"]["reason"].as_str(),
                ],
            )
            .unwrap();
        }
        if !case["excluded"].is_null() {
            db.execute(
                "INSERT INTO workspace_exclusions VALUES (?,?,?)",
                params![
                    "fixture-owner",
                    "fixture-chat",
                    case["excluded"]["reason"].as_str(),
                ],
            )
            .unwrap();
        }
        if let Some(value) = case["override"].as_bool() {
            db.execute(
                "INSERT INTO workspace_policy_defaults VALUES (?,?,?)",
                params!["fixture-owner", kind, if value { 1_i64 } else { 0_i64 }],
            )
            .unwrap();
        }
        db.execute(
            "INSERT INTO user_preferences VALUES (?,?,?,?)",
            params![
                "fixture-owner",
                "workspace_policy_revision",
                case["revision"].as_i64().unwrap().to_string(),
                0,
            ],
        )
        .unwrap();
        for (key, value) in [
            ("capability:read".into(), case["read_pref"].as_str()),
            (
                format!("ai_disabled_account:{account}"),
                case["account_pref"].as_str(),
            ),
        ] {
            if let Some(value) = value {
                db.execute(
                    "INSERT INTO user_preferences VALUES (?,?,?,?)",
                    params!["fixture-owner", key, value, 0],
                )
                .unwrap();
            }
        }
        db
    }
    fn cases() -> Value {
        serde_json::from_str(include_str!("../tests/fixtures/workspace_chat_policy.json")).unwrap()
    }

    #[test]
    fn actual_scoped_sql_reader_matches_shared_python_policy_fixture() {
        let owner = AdmittedOwner::from_admission("fixture-owner").unwrap();
        let fixtures = cases();
        for case in fixtures.as_array().unwrap() {
            let connection = fixture(case);
            // The test can only read the disposable fixture after seeding.
            connection.execute_batch("PRAGMA query_only=ON;").unwrap();
            let store = ReadStore { connection };
            let item = row(case["account_ref"].as_str().unwrap());
            // Existing trusted route gate supplied this typed fact before
            // reading the list. Never establish an owner or grant read here.
            let read = if case["expected"]["status"] == 403 {
                ReadCapabilityFact::Disabled
            } else {
                ReadCapabilityFact::Enabled
            };
            let result = store.workspace_policy_for_list_row(&owner, &item, read);
            let actual = match result {
                Ok(body) => json!({"status":200,"body":body}),
                Err(WorkspacePolicyReadError::Projection(
                    WorkspaceProjectionError::ReadCapabilityDisabled,
                )) => json!({"status":403,"body":{"error":"read_capability_disabled"}}),
                Err(error) => panic!("{}: {error:?}", case["id"]),
            };
            assert_eq!(actual, case["expected"], "{}", case["id"]);
        }
    }

    #[test]
    fn denial_before_sql_and_missing_or_changed_scope_fail_closed() {
        let owner = AdmittedOwner::from_admission("fixture-owner").unwrap();
        let item = row("fixture-account");
        let blank = ReadStore {
            connection: Connection::open_in_memory().unwrap(),
        };
        assert!(matches!(
            blank.workspace_policy_for_list_row(&owner, &item, ReadCapabilityFact::Disabled),
            Err(WorkspacePolicyReadError::Projection(
                WorkspaceProjectionError::ReadCapabilityDisabled
            ))
        ));
        assert!(matches!(
            blank.workspace_policy_for_list_row(&owner, &item, ReadCapabilityFact::Unverified),
            Err(WorkspacePolicyReadError::Projection(
                WorkspaceProjectionError::ReadCapabilityUnverified
            ))
        ));
        assert!(matches!(
            blank.workspace_policy_for_list_row(&owner, &item, ReadCapabilityFact::Enabled),
            Err(WorkspacePolicyReadError::Storage(_))
        ));
        let fixtures = cases();
        let store = ReadStore {
            connection: fixture(&fixtures[0]),
        };
        let absent = AdmittedOwner::from_admission("absent").unwrap();
        assert!(matches!(
            store.workspace_policy_for_list_row(&absent, &item, ReadCapabilityFact::Enabled),
            Err(WorkspacePolicyReadError::ConversationNotFound)
        ));
        let foreign = AdmittedOwner::from_admission("foreign-owner").unwrap();
        assert!(matches!(
            store.workspace_policy_for_list_row(&foreign, &item, ReadCapabilityFact::Enabled),
            Err(WorkspacePolicyReadError::Projection(
                WorkspaceProjectionError::ScopeMismatch
            ))
        ));
        for changed in [
            ConversationListRow {
                account_ref: "wrong-account".into(),
                ..row("fixture-account")
            },
            ConversationListRow {
                peer_id: "wrong-peer".into(),
                ..row("fixture-account")
            },
            ConversationListRow {
                source: "sms".into(),
                ..row("fixture-account")
            },
            ConversationListRow {
                sender: "stale name".into(),
                ..row("fixture-account")
            },
        ] {
            assert!(matches!(
                store.workspace_policy_for_list_row(&owner, &changed, ReadCapabilityFact::Enabled),
                Err(WorkspacePolicyReadError::Projection(
                    WorkspaceProjectionError::ScopeMismatch
                ))
            ));
        }
        store.connection.execute_batch("INSERT INTO phone_conversation_aliases VALUES ('fixture-owner','fixture-chat','foreign-chat');").unwrap();
        assert!(matches!(
            store.workspace_policy_for_list_row(&owner, &item, ReadCapabilityFact::Enabled),
            Err(WorkspacePolicyReadError::ConversationNotFound)
        ));
    }

    #[test]
    fn malformed_stored_policy_facts_never_return_metadata() {
        let owner = AdmittedOwner::from_admission("fixture-owner").unwrap();
        let item = row("fixture-account");
        let fixtures = cases();
        for corrupt in [
            "UPDATE conversations SET conversation_kind='invalid' WHERE user_id='fixture-owner'",
            "INSERT INTO workspace_chat_rules VALUES ('fixture-owner','fixture-chat','invalid','fixture')",
            "UPDATE user_preferences SET value='invalid' WHERE user_id='fixture-owner' AND key='workspace_policy_revision'",
            "UPDATE user_preferences SET value='-1' WHERE user_id='fixture-owner' AND key='workspace_policy_revision'",
            "UPDATE user_preferences SET value=char(28)||'7' WHERE user_id='fixture-owner' AND key='workspace_policy_revision'",
            "UPDATE user_preferences SET value='7'||char(29) WHERE user_id='fixture-owner' AND key='workspace_policy_revision'",
            "UPDATE user_preferences SET value=char(30)||'7' WHERE user_id='fixture-owner' AND key='workspace_policy_revision'",
            "UPDATE user_preferences SET value='7'||char(31) WHERE user_id='fixture-owner' AND key='workspace_policy_revision'",
        ] {
            let connection=fixture(&fixtures[0]);
            connection.execute_batch(corrupt).unwrap();
            connection.execute_batch("PRAGMA query_only=ON;").unwrap();
            let store=ReadStore { connection };
            assert!(matches!(store.workspace_policy_for_list_row(&owner,&item,ReadCapabilityFact::Enabled),
                Err(WorkspacePolicyReadError::InvalidStoredFacts)), "{corrupt}");
        }
        let connection = fixture(&fixtures[0]);
        connection.execute_batch("DELETE FROM user_preferences WHERE user_id='fixture-owner' AND key='workspace_policy_revision'; PRAGMA query_only=ON;").unwrap();
        let store = ReadStore { connection };
        assert_eq!(
            store
                .workspace_policy_for_list_row(&owner, &item, ReadCapabilityFact::Enabled)
                .unwrap()["policy_revision"],
            0
        );
    }
}
