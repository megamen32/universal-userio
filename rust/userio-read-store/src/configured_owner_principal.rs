//! Private configured-service owner observation, after the existing verified
//! match. No principal admission, capability decision or resource routing.

use crate::{
    auth_startup_config::SelectedAuthStartup, configured_auth_match::ConfiguredServiceMatch,
    ReadStore,
};
use rusqlite::{Connection, Transaction};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ConfiguredOwnerError {
    ReadOnlyRequired,
    WriteTransactionRequired,
    ConfiguredServiceMismatch,
    MissingConfiguredOwner,
    AmbiguousConfiguredOwner,
    InvalidOwnerIdentity,
    StoreUnavailable,
    StoreMismatch,
    OwnerChanged,
}

/// Exact validated metadata from the configured owner row. No public
/// constructor, privilege flags, serialization or Debug implementation.
#[derive(Eq, PartialEq)]
pub(crate) struct ConfiguredOwnerFacts {
    user_id: String,
    username: String,
    role: String,
}

impl ConfiguredOwnerFacts {
    pub(crate) fn user_id(&self) -> &str {
        &self.user_id
    }

    pub(crate) fn username(&self) -> &str {
        &self.username
    }

    pub(crate) fn role(&self) -> &str {
        &self.role
    }
}

/// Keep the verified comparison and exact read-store identity together.
/// Only the actual verified stage can construct this receipt. It is not
/// an admitted owner, service capability or route permission.
#[derive(Clone, Eq, PartialEq)]
pub(super) struct ConnectedAccountScope {
    pub(super) user_id: String,
    pub(super) account_id: String,
    pub(super) provider: String,
    pub(super) reference: String,
}
enum OwnerObservation {
    Service(ConfiguredServiceMatch),
    RetainedStage { writer: usize },
    ConnectedAccount { writer: usize, scope: ConnectedAccountScope },
}
pub(crate) struct VerifiedConfiguredOwner<'s> {
    store: &'s ReadStore,
    observation: OwnerObservation,
    facts: ConfiguredOwnerFacts,
}

impl VerifiedConfiguredOwner<'_> {
    pub(crate) fn matches_presented_authorization(&self, authorization: &str) -> bool {
        match &self.observation {
            OwnerObservation::Service(matched) => matched.matches_presented_authorization(authorization),
            _ => false,
        }
    }

    /// A later internal consumer must use the same store and reobserve the
    /// configured row before consuming these identity facts. No resource
    /// authorization decision is made here.
    pub(crate) fn current_identity(
        &self,
        store: &ReadStore,
    ) -> Result<&ConfiguredOwnerFacts, ConfiguredOwnerError> {
        if !std::ptr::eq(self.store, store) {
            return Err(ConfiguredOwnerError::StoreMismatch);
        }
        let current = match &self.observation {
            OwnerObservation::ConnectedAccount { scope, .. } => {
                require_read_only(&store.connection)?;
                lookup_connected_user_rows(&store.connection, scope)?
            }
            _ => lookup_owner(&store.connection)?,
        };
        if current != self.facts {
            return Err(ConfiguredOwnerError::OwnerChanged);
        }
        Ok(&self.facts)
    }

    pub(crate) fn observe_current_writer_identity(
        &self, connection: &Connection,
    ) -> Result<ConfiguredOwnerFacts, ConfiguredOwnerError> {
        use ConfiguredOwnerError::*;
        let current = match &self.observation {
            OwnerObservation::Service(_) => lookup_owner_rows(connection)?,
            OwnerObservation::RetainedStage { writer } => {
                if connection as *const Connection as usize != *writer { return Err(StoreMismatch); }
                lookup_owner_rows(connection)?
            }
            OwnerObservation::ConnectedAccount { writer, scope } => {
                if connection as *const Connection as usize != *writer { return Err(StoreMismatch); }
                lookup_connected_user_rows(connection,scope)?
            }
        };
        if current != self.facts { return Err(OwnerChanged); }
        Ok(current)
    }

    pub(super) fn selected_poll_account(&self) -> Option<(&str,&str)> {
        match &self.observation {
            OwnerObservation::ConnectedAccount { scope, .. } => Some((&scope.account_id,&scope.provider)),
            _ => None,
        }
    }

    #[cfg(all(target_os="linux", target_pointer_width="64",
        any(target_env="gnu",target_env="musl"), feature="audited-writer-sqlite",
        feature="raw-http-transport",feature="max-native-provider-config",feature="gmail-native-imap"))]
    pub(super) fn observe_selected_connected_owner<'store>(
        &self, store: &'store ReadStore,
        selected: &configured_global_connected_poll_source::GlobalSelectedAccount<'_, '_, '_>,
        writer: &Connection,
    ) -> Result<VerifiedConfiguredOwner<'store>,ConfiguredOwnerError> {
        use ConfiguredOwnerError::*;
        let OwnerObservation::RetainedStage { writer: retained } = &self.observation else {
            return Err(StoreMismatch);
        };
        if writer as *const Connection as usize != *retained { return Err(StoreMismatch); }
        self.current_identity(store)?;
        let scope = selected.checked_scope(store,self).map_err(|_| StoreMismatch)?;
        require_read_only(&store.connection)?;
        let facts = lookup_connected_user_rows(&store.connection,&scope)?;
        if lookup_connected_user_rows(writer,&scope)? != facts { return Err(OwnerChanged); }
        Ok(VerifiedConfiguredOwner {
            store, observation: OwnerObservation::ConnectedAccount { writer:*retained, scope }, facts,
        })
    }
}

fn require_read_only(connection: &Connection) -> Result<(),ConfiguredOwnerError> {
    use ConfiguredOwnerError::*;
    let query_only: bool = connection
        .query_row("PRAGMA query_only", [], |row| row.get(0))
        .map_err(|_| StoreUnavailable)?;
    if !query_only
        && !connection
            .is_readonly("main")
            .map_err(|_| StoreUnavailable)?
    {
        return Err(ReadOnlyRequired);
    }

    Ok(())
}

fn lookup_owner(connection: &Connection) -> Result<ConfiguredOwnerFacts,ConfiguredOwnerError> {
    require_read_only(connection)?;
    lookup_owner_rows(connection)
}

fn lookup_connected_user_rows(connection:&Connection,scope:&ConnectedAccountScope)
    -> Result<ConfiguredOwnerFacts,ConfiguredOwnerError> {
    use ConfiguredOwnerError::*;
    let mut statement=connection.prepare(
        "SELECT u.id,u.username,u.role,a.provider,a.can_read,a.enabled,a.credential_ref
         FROM main.provider_accounts a LEFT JOIN main.users u ON u.id=a.user_id COLLATE BINARY
         WHERE a.user_id=?1 COLLATE BINARY AND a.id=?2 COLLATE BINARY LIMIT 2"
    ).map_err(|_|StoreUnavailable)?;
    let mut rows=statement.query(rusqlite::params![scope.user_id,scope.account_id]).map_err(|_|StoreUnavailable)?;
    let row=rows.next().map_err(|_|StoreUnavailable)?.ok_or(MissingConfiguredOwner)?;
    let id:Option<String>=row.get(0).map_err(|_|InvalidOwnerIdentity)?;
    let username:Option<String>=row.get(1).map_err(|_|InvalidOwnerIdentity)?;
    let role:Option<String>=row.get(2).map_err(|_|InvalidOwnerIdentity)?;
    let provider:String=row.get(3).map_err(|_|InvalidOwnerIdentity)?;
    let can_read:i64=row.get(4).map_err(|_|InvalidOwnerIdentity)?;
    let enabled:i64=row.get(5).map_err(|_|InvalidOwnerIdentity)?;
    let reference:String=row.get(6).map_err(|_|InvalidOwnerIdentity)?;
    if rows.next().map_err(|_|StoreUnavailable)?.is_some() { return Err(AmbiguousConfiguredOwner); }
    let (Some(user_id),Some(username),Some(role))=(id,username,role) else { return Err(MissingConfiguredOwner); };
    if user_id != scope.user_id || user_id.trim().is_empty() || username.trim().is_empty()
      || user_id.chars().any(char::is_control) || username.chars().any(char::is_control)
      || !matches!(role.as_str(),"user"|"owner") || provider != scope.provider
      || reference != scope.reference || can_read != 1 || enabled != 1 {
        return Err(InvalidOwnerIdentity);
    }
    if !crate::owner_read_router::connected_read_preference(connection,&user_id).map_err(|_|StoreUnavailable)? {
        return Err(InvalidOwnerIdentity);
    }
    Ok(ConfiguredOwnerFacts { user_id,username,role })
}

/// Fresh configured credential verification and exact owner observation on
/// the caller's held writable transaction. This is operation metadata, not
/// an activated writer or independent permission. Keep the read-only
/// observer's original guard on every other path.
pub(crate) fn observe_configured_write_owner(
    tx: &Transaction<'_>,
    policy: &SelectedAuthStartup,
    authorization: &str,
) -> Result<ConfiguredOwnerFacts, ConfiguredOwnerError> {
    use ConfiguredOwnerError::*;
    let _matched = policy
        .match_service(authorization)
        .map_err(|_| ConfiguredServiceMismatch)?
        .ok_or(ConfiguredServiceMismatch)?;
    let query_only: bool = tx
        .query_row("PRAGMA query_only", [], |row| row.get(0))
        .map_err(|_| StoreUnavailable)?;
    if query_only || tx.is_readonly("main").map_err(|_| StoreUnavailable)? || tx.is_autocommit() {
        return Err(WriteTransactionRequired);
    }
    lookup_owner_rows(tx)
}

fn lookup_owner_rows(
    connection: &Connection,
) -> Result<ConfiguredOwnerFacts, ConfiguredOwnerError> {
    use ConfiguredOwnerError::*;
    // The existing store.owner() selects this one setting and its exact user
    // row. Keep that identity, but refuse an ambiguous or malformed state
    // instead of choosing a row or inventing a default. A LEFT JOIN also
    // lets the uniqueness check see an orphaned duplicate setting.
    let mut statement = connection
        .prepare(
            "SELECT s.value,u.id,u.username,u.role FROM main.settings s
             LEFT JOIN main.users u ON u.id=s.value
             WHERE s.key='service_owner_user_id' COLLATE BINARY LIMIT 2",
        )
        .map_err(|_| StoreUnavailable)?;
    let mut rows = statement.query([]).map_err(|_| StoreUnavailable)?;
    let Some(row) = rows.next().map_err(|_| StoreUnavailable)? else {
        return Err(MissingConfiguredOwner);
    };
    let setting: Option<String> = row.get(0).map_err(|_| InvalidOwnerIdentity)?;
    let user_id: Option<String> = row.get(1).map_err(|_| InvalidOwnerIdentity)?;
    let username: Option<String> = row.get(2).map_err(|_| InvalidOwnerIdentity)?;
    let role: Option<String> = row.get(3).map_err(|_| InvalidOwnerIdentity)?;
    if rows.next().map_err(|_| StoreUnavailable)?.is_some() {
        return Err(AmbiguousConfiguredOwner);
    }
    let (Some(setting), Some(user_id), Some(username), Some(role)) =
        (setting, user_id, username, role)
    else {
        return Err(MissingConfiguredOwner);
    };

    // The durable bootstrap requires an exact owner-role row. A corrupt
    // setting or identity is a refusal, not an ordinary verifier no-match.
    // Keep lexical identity unchanged; never normalize it into another user.
    if setting != user_id
        || user_id.trim().is_empty()
        || username.trim().is_empty()
        || user_id.chars().any(char::is_control)
        || username.chars().any(char::is_control)
        || role != "owner"
    {
        return Err(InvalidOwnerIdentity);
    }
    Ok(ConfiguredOwnerFacts {
        user_id,
        username,
        role,
    })
}

impl ReadStore {
    // Background selected-stage work has no HTTP request. Only the exact
    // activated owner's retained read store can supply this observation;
    // it deliberately cannot satisfy any HTTP authorization check.
    #[cfg(all(target_os = "linux", target_pointer_width = "64",
        any(target_env = "gnu", target_env = "musl"),
        feature = "audited-writer-sqlite", feature = "raw-http-transport"))]
    pub(crate) fn observe_retained_stage_owner(
        &self,
        stage: &crate::read_process_startup::trusted_composition::ActivatedPrimaryStage,
    ) -> Result<VerifiedConfiguredOwner<'_>, ConfiguredOwnerError> {
        let (id, username, writer) = stage.verify_poll_read_owner(self)
            .map_err(|_| ConfiguredOwnerError::StoreMismatch)?;
        let facts = lookup_owner(&self.connection)?;
        if facts.user_id() != id || facts.username() != username {
            return Err(ConfiguredOwnerError::OwnerChanged);
        }
        Ok(VerifiedConfiguredOwner { store: self, observation:OwnerObservation::RetainedStage { writer }, facts })
    }

    pub(crate) fn observe_configured_owner(
        &self,
        matched: ConfiguredServiceMatch,
    ) -> Result<VerifiedConfiguredOwner<'_>, ConfiguredOwnerError> {
        Ok(VerifiedConfiguredOwner {
            store: self,
            observation: OwnerObservation::Service(matched),
            facts: lookup_owner(&self.connection)?,
        })
    }
}

#[cfg(test)]
#[path = "configured_owner_principal_tests.rs"]
mod tests;

// Separate existing-owner bootstrap observation; no owner creation or authority.
#[path = "earliest_owner_bootstrap_observation.rs"]
pub(crate) mod earliest_owner_bootstrap_observation;

#[path = "configured_sms_enrollment_observation.rs"]
#[allow(dead_code)]
pub(crate) mod configured_sms_enrollment_observation;

#[path = "configured_gmail_registration_observation.rs"]
#[allow(dead_code)]
pub(crate) mod configured_gmail_registration_observation;

#[path = "configured_matrix_poll_source.rs"]
#[allow(dead_code)]
pub(crate) mod configured_matrix_poll_source;

#[path = "configured_connected_poll_source.rs"]
#[allow(dead_code)]
pub(crate) mod configured_connected_poll_source;

#[path = "configured_max_poll_source.rs"]
#[allow(dead_code)]
pub(crate) mod configured_max_poll_source;

#[cfg(all(
    target_os = "linux",
    any(feature = "max-native-provider-config", feature = "gmail-native-imap",feature="vk-native-provider-config",feature="yandex-native-provider-config")
))]
#[path = "configured_connected_vault.rs"]
mod configured_connected_vault;
#[cfg(all(target_os="linux",feature="vk-native-provider-config"))]
#[path="configured_vk_personal_source.rs"]
pub(crate) mod configured_vk_personal_source;
#[cfg(all(target_os="linux",feature="yandex-native-provider-config"))]
#[path="configured_yandex_connected_source.rs"]
pub(crate) mod configured_yandex_connected_source;

#[cfg(all(
    target_os = "linux",
    any(feature = "max-native-provider-config", feature = "gmail-native-imap",feature="yandex-native-provider-config")
))]
#[path = "configured_explicit_ca_source.rs"]
mod configured_explicit_ca_source;
#[path = "configured_gmail_connected_source.rs"]
#[allow(dead_code)]
pub(crate) mod configured_gmail_connected_source;
#[path="configured_inbound_write.rs"]
mod configured_inbound_write;

#[cfg(all(target_os = "linux", target_pointer_width = "64",
    any(target_env = "gnu", target_env = "musl"),
    feature = "audited-writer-sqlite", feature = "raw-http-transport",
    feature = "max-native-provider-config", feature = "gmail-native-imap"))]
#[path = "configured_connected_worker.rs"]
pub(crate) mod configured_connected_worker;
#[path = "configured_post_ingress_consumer.rs"]
pub(crate) mod configured_post_ingress_consumer;

#[cfg(all(target_os="linux", target_pointer_width="64",
    any(target_env="gnu",target_env="musl"), feature="audited-writer-sqlite",
    feature="raw-http-transport",feature="max-native-provider-config",feature="gmail-native-imap"))]
#[path="configured_global_connected_poll_source.rs"]
mod configured_global_connected_poll_source;

#[cfg(all(unix,feature="raw-http-transport"))]
pub(crate) use configured_inbound_write::telegram_passive_ingress::{commit_passive_telegram, commit_passive_telegram_with_body, PassiveIngressOutcome};
#[cfg(all(unix,feature="raw-http-transport"))]
pub(crate) use configured_inbound_write::InboundWriteError;
