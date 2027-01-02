//! Internal read-only construction of the trusted workspace policy snapshot.
//! The caller already admitted the owner/list request. This does not read
//! credentials, establish a principal, grant access, or perform policy/AI
//! actions. No live composition or public route is supplied here.
use crate::{
    conversations::ConversationListRow,
    workspace_chat_policy::{
        project_workspace_policy_for_scope, ConversationKind, ExplicitRule, LegacyExclusion,
        PolicyAction, ReadCapabilityFact, VerifiedWorkspacePolicyFacts, WorkspacePolicyScope,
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
    InvalidConversationId,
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
        require_verified_read(read)?;
        let snapshot = self.connection.unchecked_transaction()?;
        let scope = WorkspacePolicyScope {
            owner: owner.user_id(),
            conversation_id: &row.id,
            source: &row.source,
            account_ref: &row.account_ref,
            peer_id: &row.peer_id,
            chat_name: &row.sender,
        };
        let result = read_snapshot(&snapshot, owner, &row.id, Some(scope), read)?;
        snapshot.commit()?;
        Ok(result)
    }

    /// Reuse the fixed existing policy projection for an actual current
    /// search row in the caller's retained read transaction. No nested
    /// snapshot, alias fallback or broad metadata getter. The caller must
    /// already hold its verified read fact and independently scoped row.
    pub(crate) fn workspace_policy_for_search_row_in_snapshot(
        &self,
        owner: &AdmittedOwner<'_>,
        row: &crate::search_final_rows::SearchFinalRow,
        snapshot: &rusqlite::Transaction<'_>,
        read: ReadCapabilityFact,
    ) -> Result<Value, WorkspacePolicyReadError> {
        require_verified_read(read)?;
        if !std::ptr::eq(&self.connection, &**snapshot)
            || snapshot.is_autocommit()
            || row.admitted_owner != owner.user_id()
        {
            return Err(WorkspacePolicyReadError::InvalidStoredFacts);
        }
        let canonical = row
            .conversation_id
            .trim_matches(|c: char| c.is_whitespace() || ('\u{1c}'..='\u{1f}').contains(&c));
        if canonical.is_empty()
            || canonical.chars().count() > 128
            || canonical != row.conversation_id
        {
            return Err(WorkspacePolicyReadError::InvalidConversationId);
        }
        let scope = WorkspacePolicyScope {
            owner: owner.user_id(),
            conversation_id: &row.conversation_id,
            source: &row.source,
            account_ref: &row.account_ref,
            peer_id: &row.peer_id,
            chat_name: &row.sender,
        };
        read_snapshot(snapshot, owner, &row.conversation_id, Some(scope), read)
    }

    /// The already-verified direct owner has selected this exact decoded ID.
    /// Legacy resolve_conversation_id does one owner-scoped alias lookup before
    /// trimming/validating the selected ID. The canonical SELECT also excludes
    /// alias rows, matching the second legacy lookup plus output-ID check:
    /// chains are missing, never recursively followed. One snapshot for all.
    pub(crate) fn workspace_policy_for_conversation_id(
        &self,
        owner: &AdmittedOwner<'_>,
        decoded_id: &str,
        read: ReadCapabilityFact,
    ) -> Result<Value, WorkspacePolicyReadError> {
        require_verified_read(read)?;
        let snapshot = self.connection.unchecked_transaction()?;
        let result = Self::workspace_policy_for_conversation_id_in_snapshot(
            owner, decoded_id, read, &snapshot,
        )?;
        snapshot.commit()?;
        Ok(result)
    }

    /// The caller retains the actual same-store read admission and snapshot.
    pub(crate) fn workspace_policy_for_conversation_id_in_snapshot(
        owner: &AdmittedOwner<'_>,
        decoded_id: &str,
        read: ReadCapabilityFact,
        snapshot: &rusqlite::Transaction<'_>,
    ) -> Result<Value, WorkspacePolicyReadError> {
        require_verified_read(read)?;
        let resolved: Option<String> = snapshot.query_row(
            "SELECT canonical_id FROM phone_conversation_aliases WHERE user_id=?1 AND old_id=?2",
            params![owner.user_id(), decoded_id],
            |r| r.get(0),
        ).optional()?;
        let canonical = resolved
            .as_deref()
            .unwrap_or(decoded_id)
            .trim_matches(|c: char| c.is_whitespace() || ('\u{1c}'..='\u{1f}').contains(&c));
        if canonical.is_empty() || canonical.chars().count() > 128 {
            return Err(WorkspacePolicyReadError::InvalidConversationId);
        }
        read_snapshot(snapshot, owner, canonical, None, read)
    }
}

pub(crate) fn require_verified_read(
    read: ReadCapabilityFact,
) -> Result<(), WorkspacePolicyReadError> {
    match read {
        ReadCapabilityFact::Enabled => Ok(()),
        ReadCapabilityFact::Disabled => {
            Err(WorkspaceProjectionError::ReadCapabilityDisabled.into())
        }
        ReadCapabilityFact::Unverified => {
            Err(WorkspaceProjectionError::ReadCapabilityUnverified.into())
        }
    }
}

fn read_snapshot(
    db: &Connection,
    owner: &AdmittedOwner<'_>,
    conversation_id: &str,
    expected_scope: Option<WorkspacePolicyScope<'_>>,
    read: ReadCapabilityFact,
) -> Result<Value, WorkspacePolicyReadError> {
    read_snapshot_with_revision(db, owner, conversation_id, expected_scope, read, None)
}

/// A bounded caller-owned list snapshot may supply the already-observed
/// exact owner revision from this same transaction. Existing callers
/// continue to observe it in the original place below.
fn read_snapshot_with_revision(
    db: &Connection,
    owner: &AdmittedOwner<'_>,
    conversation_id: &str,
    expected_scope: Option<WorkspacePolicyScope<'_>>,
    read: ReadCapabilityFact,
    observed_revision: Option<i64>,
) -> Result<Value, WorkspacePolicyReadError> {
    let uid = owner.user_id();
    // Same exact owner-scoped workspace_chat_rules joins. List callers also
    // require the originally selected row scope; direct callers supply only
    // the already admitted and resolved canonical ID. Aliases never appear.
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
            params![uid, conversation_id],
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
    let scope = WorkspacePolicyScope {
        owner: uid,
        conversation_id: &stored.id,
        source: &stored.source,
        account_ref: &stored.account_ref,
        peer_id: &stored.peer_id,
        chat_name: &stored.chat_name,
    };
    if stored.id != conversation_id || expected_scope.is_some_and(|expected| expected != scope) {
        return Err(WorkspaceProjectionError::ScopeMismatch.into());
    }
    let kind = kind(&stored.kind)?;
    let explicit_rule = match (&stored.rule_id, &stored.rule_action) {
        (Some(id), Some(raw)) if id == &stored.id => Some(ExplicitRule {
            action: action(raw)?,
            reason: stored.rule_reason.as_deref(),
        }),
        (None, None) if stored.rule_reason.is_none() => None,
        _ => return Err(WorkspacePolicyReadError::InvalidStoredFacts),
    };
    let exclusion = match &stored.excluded_id {
        Some(id) if id == &stored.id => Some(LegacyExclusion {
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
    let revision = match observed_revision {
        Some(revision) => revision,
        None => policy_revision(preference(db, uid, "workspace_policy_revision")?.as_deref())?,
    };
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
        scope,
        read,
        kind,
        explicit_rule,
        exclusion,
        default_override,
        account_pref_is_one,
        revision,
    };
    Ok(project_workspace_policy_for_scope(
        owner,
        expected_scope.unwrap_or(scope),
        facts,
    )?)
}

#[path = "workspace_policy_chat_list.rs"]
#[allow(dead_code)]
pub(crate) mod chat_list;

#[path = "workspace_exclusions_read.rs"]
#[allow(dead_code)]
pub(crate) mod exclusions;

#[path = "workspace_claim_log_read.rs"]
#[allow(dead_code)]
pub(crate) mod claim_log;

#[path = "workspace_claim_transition.rs"]
#[allow(dead_code)]
pub(crate) mod claim_transition;
#[path = "workspace_automatic_claim.rs"]
pub(crate) mod automatic_claim;
#[path = "workspace_automatic_claim_context.rs"]
pub(crate) mod automatic_claim_context;

#[path = "workspace_triage_begin.rs"]
#[allow(dead_code)]
pub(crate) mod triage_begin;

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

// Private existing workspace.policy.get read-only defaults and revision.
#[allow(dead_code)]
#[path = "workspace_policy_defaults_read.rs"]
pub(crate) mod defaults;

// Private existing primary MCP workspace.policy.evaluate display response.
#[allow(dead_code)]
#[path = "workspace_policy_evaluate_mcp.rs"]
pub(crate) mod mcp_evaluate;
