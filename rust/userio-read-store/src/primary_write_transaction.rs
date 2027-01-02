//! Shared exact primary write admission. Only the fixed existing send-gated
//! operations may use the retained raw principal and transaction effect.
//! No writer opening, activation, listener/route or owner receipt escapes.
use crate::{
    auth_startup_config::SelectedAuthStartup,
    configured_owner_principal::{observe_configured_write_owner, VerifiedConfiguredOwner},
    draft_expiry_effect::{stage_owner_expiry, DraftExpiryError},
    owner_read_router::{project_capability_status, validate_preference_schema},
    private_stored_token::{
        match_stored_bearer, Scope, StoredGateObservation, VerifiedStoredToken,
    },
    AdmittedOwner, ReadStore,
};
use rusqlite::{Connection, OptionalExtension, Transaction, TransactionBehavior};
use userio_core::{RestrictionRefusalObservation, StoredHttpStage};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum PrimaryWriteOperation {
    TriageSet,
    PolicyDefaultSet,
    TelegramBotsSet,
    PolicyChatSet,
    ExclusionAdd,
    ExclusionRemove,
    TriageFeedback,
    MessagesPrepare,
    DraftStatus,
    DraftReconcile,
    DraftUpdate,
    DraftDelete,
    MarkSeen,
    WorkspaceClaim,
    WorkspaceRenew,
    WorkspaceComplete,
    WorkspaceFail,
    DeleteLocalConversation,
    ConversationGet,
    ChannelsReadChat,
    MessengerStoredHistory,
    MessagesApprovedReplay,
}
impl PrimaryWriteOperation {
    // Legacy mark_seen and local conversation deletion are read-capability mutations; the stored
    // restriction tail still excludes all read-only/delegated tokens.
    pub(crate) fn requires_send(self) -> bool {
        !matches!(
            self,
            Self::MarkSeen
                | Self::WorkspaceClaim
                | Self::WorkspaceRenew
                | Self::WorkspaceComplete
                | Self::WorkspaceFail
                | Self::DeleteLocalConversation
                | Self::ConversationGet
                | Self::ChannelsReadChat
                | Self::MessengerStoredHistory
        )
    }
    pub(crate) fn tool(self) -> &'static str {
        match self {
            Self::TriageSet => "userio.workspace.triage.set",
            Self::PolicyDefaultSet => "userio.workspace.policy.set_default",
            Self::TelegramBotsSet => "userio.workspace.policy.telegram_bots.set",
            Self::PolicyChatSet => "userio.workspace.policy.chats.set",
            Self::ExclusionAdd => "userio.workspace.exclusions.add",
            Self::ExclusionRemove => "userio.workspace.exclusions.remove",
            Self::TriageFeedback => "userio.workspace.triage.feedback",
            Self::MessagesPrepare => "userio.messages.prepare",
            Self::DraftStatus => "userio.draft.status",
            Self::DraftReconcile => "userio.draft.reconcile_delivery",
            Self::DraftUpdate => "userio.draft.update",
            Self::DraftDelete => "userio.draft.delete",
            Self::MarkSeen => "userio.message.mark_seen",
            Self::WorkspaceClaim => "userio.workspace.claim",
            Self::WorkspaceRenew => "userio.workspace.renew",
            Self::WorkspaceComplete => "userio.workspace.complete",
            Self::WorkspaceFail => "userio.workspace.fail",
            Self::DeleteLocalConversation => "userio.conversation.delete_local",
            Self::ConversationGet => "userio.conversation.get",
            Self::ChannelsReadChat => "userio.channels.read",
            Self::MessengerStoredHistory => "userio.messenger.history",
            Self::MessagesApprovedReplay => "userio.messages.send",
        }
    }
}

#[derive(Debug)]
pub(crate) enum PrimaryWriteError {
    StoredAdmission,
    ConfiguredAdmission,
    SendDisabled,
    ReadDisabled,
    PreferenceUnavailable,
    DraftExpiry(DraftExpiryError),
    Storage(rusqlite::Error),
}
impl From<rusqlite::Error> for PrimaryWriteError {
    fn from(error: rusqlite::Error) -> Self {
        Self::Storage(error)
    }
}
/// Existing owner-wide lifecycle scope; never a delegated conversation grant.
/// The production constructor is private to the actual primary operation
/// admission module; scoped/delegated grants cannot construct this.
pub(crate) struct AdmittedDraftExpiry<'a> {
    owner: &'a AdmittedOwner<'a>,
}

impl<'a> AdmittedDraftExpiry<'a> {
    /// An existing owner-wide token must bind to the exact admitted owner
    /// instance. This does not construct an expiry scope from an owner.
    pub(crate) fn matches_owner(&self, owner: &AdmittedOwner<'_>) -> bool {
        std::ptr::eq(self.owner, owner)
    }

    pub(crate) fn owner(&self) -> &AdmittedOwner<'_> {
        self.owner
    }

    /// Synthetic-only fixture helper; no production token constructor.
    #[cfg(test)]
    pub(crate) fn for_synthetic_fixture(owner: &'a AdmittedOwner<'a>) -> Self {
        Self { owner }
    }
}

fn stage_primary_draft_lifecycle(
    tx: &Transaction<'_>,
    owner: &AdmittedOwner<'_>,
    operation: PrimaryWriteOperation,
    now: f64,
) -> Result<(), PrimaryWriteError> {
    if matches!(
        operation,
        PrimaryWriteOperation::MessagesPrepare
            | PrimaryWriteOperation::DraftStatus
            | PrimaryWriteOperation::DraftReconcile
            | PrimaryWriteOperation::ConversationGet
            | PrimaryWriteOperation::ChannelsReadChat
            | PrimaryWriteOperation::MessengerStoredHistory
            | PrimaryWriteOperation::MessagesApprovedReplay
            | PrimaryWriteOperation::DraftUpdate
    ) {
        // This runs only after real full-personal or configured-service and
        // exact send admission, inside the held transaction. No generic
        // owner-to-expiry constructor is exposed.
        let admitted = AdmittedDraftExpiry { owner };
        stage_owner_expiry(tx, &admitted, owner, now).map_err(PrimaryWriteError::DraftExpiry)?;
    }
    Ok(())
}
fn admitted_stored_token<'a>(
    db: &'a Connection,
    bearer: &str,
    now: f64,
    operation: PrimaryWriteOperation,
) -> Result<VerifiedStoredToken<'a>, PrimaryWriteError> {
    let token = match_stored_bearer(db, bearer, now)
        .map_err(|_| PrimaryWriteError::StoredAdmission)?
        .ok_or(PrimaryWriteError::StoredAdmission)?;
    check_stored_token(db, &token, now, operation)?;
    Ok(token)
}

pub(crate) fn check_stored_token(
    db: &Connection,
    token: &VerifiedStoredToken<'_>,
    now: f64,
    operation: PrimaryWriteOperation,
) -> Result<(), PrimaryWriteError> {
    use PrimaryWriteError::StoredAdmission;
    use RestrictionRefusalObservation::NoRefusalObserved;
    if !matches!(token.metadata().scope(), Scope::PersonalFull)
        || !matches!(
            token
                .observe_http_refusal(db, now, StoredHttpStage::PostOuter, "/mcp")
                .map_err(|_| StoredAdmission)?,
            StoredGateObservation::Observed(NoRefusalObserved)
        )
        || !matches!(
            token
                .observe_mcp_tail_refusal(db, now, operation.tool())
                .map_err(|_| StoredAdmission)?,
            StoredGateObservation::Observed(NoRefusalObserved)
        )
    {
        return Err(StoredAdmission);
    }
    Ok(())
}

pub(crate) fn operation_capability_enabled(
    db: &Connection,
    owner: &str,
    operation: PrimaryWriteOperation,
) -> Result<bool, PrimaryWriteError> {
    validate_preference_schema(db).map_err(|_| PrimaryWriteError::PreferenceUnavailable)?;
    let value: Option<String> = db
        .query_row(
            if operation.requires_send() {
                include_str!("owner_send_preference_value.sql")
            } else {
                "SELECT value FROM user_preferences WHERE user_id=?1 AND key='capability:read'"
            },
            [owner],
            |r| r.get(0),
        )
        .optional()?;
    Ok(project_capability_status(value.as_deref()))
}
fn checked_capability(
    db: &Connection,
    owner: &str,
    operation: PrimaryWriteOperation,
) -> Result<(), PrimaryWriteError> {
    if !operation_capability_enabled(db, owner, operation)? {
        return Err(if operation.requires_send() {
            PrimaryWriteError::SendDisabled
        } else {
            PrimaryWriteError::ReadDisabled
        });
    }
    Ok(())
}

pub(crate) fn execute_stored_write<T, E>(
    connection: &mut Connection,
    bearer: &str,
    read_outer: &VerifiedStoredToken<'_>,
    read_inner: &VerifiedStoredToken<'_>,
    operation: PrimaryWriteOperation,
    mut clock: impl FnMut() -> f64,
    effect: impl FnOnce(&Transaction<'_>, &AdmittedOwner<'_>, f64) -> Result<T, E>,
) -> Result<T, E>
where
    E: From<PrimaryWriteError> + From<rusqlite::Error>,
{
    use PrimaryWriteError::*;
    if read_outer.metadata() != read_inner.metadata()
        || !read_outer.matches_presented_bearer(bearer)
        || !read_inner.matches_presented_bearer(bearer)
    {
        return Err(StoredAdmission.into());
    }
    let tx = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let started = clock();
    let result = {
        let outer = admitted_stored_token(&tx, bearer, started, operation)?;
        let inner = admitted_stored_token(&tx, bearer, started, operation)?;
        if outer.metadata() != inner.metadata() || outer.metadata() != read_outer.metadata() {
            return Err(StoredAdmission.into());
        }
        let owner =
            AdmittedOwner::from_admission(inner.metadata().owner_id()).ok_or(StoredAdmission)?;
        checked_capability(&tx, owner.user_id(), operation)?;
        stage_primary_draft_lifecycle(&tx, &owner, operation, started)?;
        let result = effect(&tx, &owner, started)?;
        let finished = clock();
        if !finished.is_finite() || finished < started {
            return Err(StoredAdmission.into());
        }
        check_stored_token(&tx, &outer, finished, operation)?;
        check_stored_token(&tx, &inner, finished, operation)?;
        checked_capability(&tx, owner.user_id(), operation)?;
        result
    };
    tx.commit()?;
    Ok(result)
}

pub(crate) fn execute_configured_write<T, E>(
    connection: &mut Connection,
    policy: &SelectedAuthStartup,
    authorization: &str,
    read_store: &ReadStore,
    read_outer: &VerifiedConfiguredOwner<'_>,
    read_inner: &VerifiedConfiguredOwner<'_>,
    operation: PrimaryWriteOperation,
    mut clock: impl FnMut() -> f64,
    effect: impl FnOnce(&Transaction<'_>, &AdmittedOwner<'_>, f64) -> Result<T, E>,
) -> Result<T, E>
where
    E: From<PrimaryWriteError> + From<rusqlite::Error>,
{
    use PrimaryWriteError::*;
    if !read_outer.matches_presented_authorization(authorization)
        || !read_inner.matches_presented_authorization(authorization)
    {
        return Err(ConfiguredAdmission.into());
    }
    let expected_outer = read_outer
        .current_identity(read_store)
        .map_err(|_| ConfiguredAdmission)?;
    let expected_inner = read_inner
        .current_identity(read_store)
        .map_err(|_| ConfiguredAdmission)?;
    if expected_outer != expected_inner {
        return Err(ConfiguredAdmission.into());
    }
    let tx = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let started = clock();
    let result = {
        let outer = observe_configured_write_owner(&tx, policy, authorization)
            .map_err(|_| ConfiguredAdmission)?;
        let inner = observe_configured_write_owner(&tx, policy, authorization)
            .map_err(|_| ConfiguredAdmission)?;
        if outer != inner || &outer != expected_outer {
            return Err(ConfiguredAdmission.into());
        }
        let owner = AdmittedOwner::from_admission(inner.user_id()).ok_or(ConfiguredAdmission)?;
        checked_capability(&tx, owner.user_id(), operation)?;
        stage_primary_draft_lifecycle(&tx, &owner, operation, started)?;
        let result = effect(&tx, &owner, started)?;
        let finished = clock();
        if !finished.is_finite() || finished < started {
            return Err(ConfiguredAdmission.into());
        }
        let rechecked = observe_configured_write_owner(&tx, policy, authorization)
            .map_err(|_| ConfiguredAdmission)?;
        if rechecked != outer || rechecked != inner {
            return Err(ConfiguredAdmission.into());
        }
        checked_capability(&tx, owner.user_id(), operation)?;
        result
    };
    tx.commit()?;
    Ok(result)
}

// Feedback is the one primary mutation whose legacy expiry occurs after
// the feedback row is staged. Only this fixed operation can construct the
// exact owner-bound expiry receipt for the complete effect.
use crate::workspace_triage_base_schema::settings_read::feedback::store::complete::{
    apply_primary_feedback_in_transaction, parse_feedback, CompleteFeedbackError,
};
pub(crate) fn apply_primary_stored_feedback(
    connection: &mut Connection,
    bearer: &str,
    outer: &VerifiedStoredToken<'_>,
    inner: &VerifiedStoredToken<'_>,
    args: &serde_json::Value,
    clock: impl FnMut() -> f64,
) -> Result<serde_json::Value, CompleteFeedbackError> {
    parse_feedback(args)?;
    let actor = format!("mcp:{}", outer.metadata().username());
    execute_stored_write(
        connection,
        bearer,
        outer,
        inner,
        PrimaryWriteOperation::TriageFeedback,
        clock,
        |tx, owner, now| {
            apply_primary_feedback_in_transaction(
                tx,
                owner,
                &AdmittedDraftExpiry { owner },
                &actor,
                args,
                now,
            )
        },
    )
}
pub(crate) fn apply_primary_configured_feedback(
    connection: &mut Connection,
    policy: &SelectedAuthStartup,
    authorization: &str,
    store: &ReadStore,
    outer: &VerifiedConfiguredOwner<'_>,
    inner: &VerifiedConfiguredOwner<'_>,
    args: &serde_json::Value,
    clock: impl FnMut() -> f64,
) -> Result<serde_json::Value, CompleteFeedbackError> {
    parse_feedback(args)?;
    let actor = format!(
        "mcp:{}",
        outer
            .current_identity(store)
            .map_err(|_| PrimaryWriteError::ConfiguredAdmission)?
            .username()
    );
    execute_configured_write(
        connection,
        policy,
        authorization,
        store,
        outer,
        inner,
        PrimaryWriteOperation::TriageFeedback,
        clock,
        |tx, owner, now| {
            apply_primary_feedback_in_transaction(
                tx,
                owner,
                &AdmittedDraftExpiry { owner },
                &actor,
                args,
                now,
            )
        },
    )
}

#[cfg(all(unix,feature="raw-http-transport",target_os="linux",target_pointer_width="64",any(target_env="gnu",target_env="musl"),feature="audited-writer-sqlite"))]
#[path="primary_direct_http_local_create.rs"]
mod direct_http_local_create;
#[cfg(all(unix,feature="raw-http-transport",target_os="linux",target_pointer_width="64",any(target_env="gnu",target_env="musl"),feature="audited-writer-sqlite"))]
pub(crate) use direct_http_local_create::serve_direct_http_local_create;

#[cfg(all(unix,feature="raw-http-transport",target_os="linux",target_pointer_width="64",any(target_env="gnu",target_env="musl"),feature="audited-writer-sqlite"))]
#[path="primary_direct_http_conversation.rs"]
mod direct_http_conversation;
#[cfg(all(unix,feature="raw-http-transport",target_os="linux",target_pointer_width="64",any(target_env="gnu",target_env="musl"),feature="audited-writer-sqlite"))]
pub(crate) use direct_http_conversation::{direct_phone_audio_target,serve_direct_phone_audio,expiring_owner_get_target,serve_direct_http_expiring_owner_get,direct_delete_draft_id,serve_direct_http_delete_draft};

#[cfg(all(unix,feature="raw-http-transport",target_os="linux",target_pointer_width="64",any(target_env="gnu",target_env="musl"),feature="audited-writer-sqlite"))]
#[path="primary_direct_http_draft_patch.rs"]
mod direct_http_draft_patch;
#[cfg(all(unix,feature="raw-http-transport",target_os="linux",target_pointer_width="64",any(target_env="gnu",target_env="musl"),feature="audited-writer-sqlite"))]
pub(crate) use direct_http_draft_patch::serve_direct_http_patch_draft;

#[cfg(all(unix,feature="raw-http-transport",target_os="linux",target_pointer_width="64",any(target_env="gnu",target_env="musl"),feature="audited-writer-sqlite"))]
#[path="primary_direct_http_prepare.rs"]
mod direct_http_prepare;
#[cfg(all(unix,feature="raw-http-transport",target_os="linux",target_pointer_width="64",any(target_env="gnu",target_env="musl"),feature="audited-writer-sqlite"))]
pub(crate) use direct_http_prepare::serve_direct_http_messages_prepare;

#[cfg(all(unix,feature="raw-http-transport",target_os="linux",target_pointer_width="64",any(target_env="gnu",target_env="musl"),feature="audited-writer-sqlite"))]
#[path="primary_direct_http_immediate_send.rs"]
mod direct_http_immediate_send;
#[cfg(all(unix,feature="raw-http-transport",target_os="linux",target_pointer_width="64",any(target_env="gnu",target_env="musl"),feature="audited-writer-sqlite"))]
pub(crate) use direct_http_immediate_send::{personal_send_chat_id,direct_approve_draft_id,direct_reconcile_draft_id,direct_immediate_send_with_clock};

#[cfg(all(unix,feature="raw-http-transport",target_os="linux",target_pointer_width="64",any(target_env="gnu",target_env="musl"),feature="audited-writer-sqlite"))]
#[path="primary_direct_http_read_through.rs"]
mod direct_http_read_through;
#[cfg(all(unix,feature="raw-http-transport",target_os="linux",target_pointer_width="64",any(target_env="gnu",target_env="musl"),feature="audited-writer-sqlite"))]
pub(crate) use direct_http_read_through::{local_read_chat_id,serve_direct_http_read_through};
