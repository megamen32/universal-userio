//! Exact existing primary MCP principal observations. Keep configured
//! service identity separate from a stored personal token and its tail
//! restrictions; neither arm supplies a writer or provider capability.
use super::{forbidden, unavailable, NativeReadReply, PrimaryReadTool};
use crate::{
    configured_owner_principal::VerifiedConfiguredOwner,
    http_credential_dispatch::ObservedHttpCredential,
    primary_write_transaction::PrimaryWriteOperation,
    principal_resolution::{PrincipalOrigin, ResolvedPrincipal},
    private_stored_token::{Scope, StoredGateObservation, VerifiedStoredToken},
    ReadStore,
};
use userio_core::{RestrictionRefusalObservation, StoredHttpStage};

pub(in super::super) enum PrimaryPrincipalPair<'r, 's> {
    Stored(&'r VerifiedStoredToken<'s>, &'r VerifiedStoredToken<'s>),
    Configured(
        &'r VerifiedConfiguredOwner<'s>,
        &'r VerifiedConfiguredOwner<'s>,
    ),
}

impl<'r, 's> PrimaryPrincipalPair<'r, 's> {
    pub(super) fn from_observations(
        outer: &'r ResolvedPrincipal<ObservedHttpCredential<'s>>,
        inner: &'r ResolvedPrincipal<ObservedHttpCredential<'s>>,
    ) -> Result<Self, NativeReadReply> {
        match (
            outer.origin(),
            outer.principal(),
            inner.origin(),
            inner.principal(),
        ) {
            (
                PrincipalOrigin::StoredBearer,
                ObservedHttpCredential::Stored(outer),
                PrincipalOrigin::StoredBearer,
                ObservedHttpCredential::Stored(inner),
            ) if matches!(outer.metadata().scope(), Scope::PersonalFull)
                && matches!(inner.metadata().scope(), Scope::PersonalFull) =>
            {
                Ok(Self::Stored(outer, inner))
            }
            (
                PrincipalOrigin::ConfiguredService,
                ObservedHttpCredential::Configured(outer),
                PrincipalOrigin::ConfiguredService,
                ObservedHttpCredential::Configured(inner),
            ) => Ok(Self::Configured(outer, inner)),
            _ => Err(unavailable()),
        }
    }

    pub(super) fn is_configured(&self) -> bool {
        matches!(self, Self::Configured(..))
    }

    pub(super) fn accepts_tool(&self, tool: PrimaryReadTool) -> bool {
        match self {
            Self::Stored(..) => true,
            // These legacy workspace reads are owner scoped and require
            // only read capability, not a full personal profile, a connector
            // selection or a resource subscription. Other service paths stay
            // refused until their actual legacy effects are available.
            Self::Configured(..) => matches!(
                tool,
                PrimaryReadTool::Triage
                    | PrimaryReadTool::ExactCombinedSearch
                    | PrimaryReadTool::AccountsAdd
                    | PrimaryReadTool::WorkspaceExclusionsList
                    | PrimaryReadTool::WorkspaceClaimLog
                    | PrimaryReadTool::WorkspacePolicyGet
                    | PrimaryReadTool::WorkspacePolicyEvaluate
                    | PrimaryReadTool::WorkspacePolicyChatsList
                    | PrimaryReadTool::WorkspacePoll
                    | PrimaryReadTool::DiagnosticRead
            ),
        }
    }

    /// Exact legacy triage-setting request needs the same verified direct
    /// observations plus the stored token's real operation-tail restriction.
    /// This is identity admission only; it creates no writable owner receipt.
    pub(super) fn current_write_owner(
        &self,
        store: &ReadStore,
        now: f64,
        operation: PrimaryWriteOperation,
    ) -> Result<String, NativeReadReply> {
        let owner = self.current_owner(store, now, None)?;
        if let Self::Stored(outer, inner) = self {
            current_tool_receipts(store, outer, inner, now, operation.tool())?;
        }
        Ok(owner)
    }

    pub(in super::super) fn current_exact_search_owner(
        &self,
        store: &ReadStore,
        tool: PrimaryReadTool,
    ) -> Result<String, NativeReadReply> {
        if !matches!(
            tool,
            PrimaryReadTool::ExactCombinedSearch | PrimaryReadTool::StoredChannelsList
        ) {
            return Err(forbidden());
        }
        self.current_owner(store, super::current_time()?, Some(tool))
    }

    /// Both actual raw observations are still bound to the same current owner,
    /// exact tool restriction and retained connection. No configured owner
    /// receipt is manufactured from a stored PersonalFull bearer.
    pub(in super::super) fn exact_search_capabilities(
        &self,
        store: &ReadStore,
        owner: &str,
        snapshot: &rusqlite::Transaction<'_>,
        require_download: bool,
        tool: PrimaryReadTool,
    ) -> Result<crate::verified_read_admission::VerifiedCapabilityMask, NativeReadReply> {
        if !std::ptr::eq(&store.connection, &**snapshot)
            || snapshot.is_autocommit()
            || self.current_exact_search_owner(store, tool)? != owner
        {
            return Err(unavailable());
        }
        let (read, download) = match self {
            Self::Stored(..) => {
                let cap = crate::owner_read_router::observed_direct_capabilities(
                    snapshot, owner,
                )
                .map_err(|_| unavailable())?;
                (cap.read(), cap.download())
            }
            Self::Configured(outer, inner) => {
                let a = store
                    .configured_capabilities_in_snapshot(outer, snapshot)
                    .map_err(|_| unavailable())?;
                let b = store
                    .configured_capabilities_in_snapshot(inner, snapshot)
                    .map_err(|_| unavailable())?;
                (a.read() && b.read(), a.download() && b.download())
            }
        };
        if !read
            || (require_download && !download)
            || self.current_exact_search_owner(store, tool)? != owner
        {
            return Err(unavailable());
        }
        Ok(crate::verified_read_admission::VerifiedCapabilityMask {
            read,
            download,
            send: false,
        })
    }

    pub(super) fn current_owner(
        &self,
        store: &ReadStore,
        now: f64,
        tool: Option<PrimaryReadTool>,
    ) -> Result<String, NativeReadReply> {
        if tool.is_some_and(|tool| !self.accepts_tool(tool)) {
            return Err(forbidden());
        }
        match self {
            Self::Stored(outer, inner) => {
                match tool {
                    Some(tool) => current_receipts(store, outer, inner, now, tool)?,
                    None => current_post_receipts(store, outer, inner, now)?,
                }
                Ok(inner.metadata().owner_id().to_owned())
            }
            Self::Configured(outer, inner) => {
                // Both actual matching configured-service observations retain
                // the same read store and reobserve the configured owner row.
                // Legacy service_account is not PersonalFull and has no
                // stored token restriction tail. Per-tool read capability
                // is checked in the retained snapshot by the common caller.
                let a = outer.current_identity(store).map_err(|_| unavailable())?;
                let b = inner.current_identity(store).map_err(|_| unavailable())?;
                if a != b || b.role() != "owner" {
                    return Err(unavailable());
                }
                Ok(b.user_id().to_owned())
            }
        }
    }
}

fn current_post_receipts(
    store: &ReadStore,
    outer: &VerifiedStoredToken<'_>,
    inner: &VerifiedStoredToken<'_>,
    now: f64,
) -> Result<(), NativeReadReply> {
    if outer.metadata() != inner.metadata() {
        return Err(forbidden());
    }
    for receipt in [outer, inner] {
        // The actual primary POST outer restriction gate precedes reading
        // its body. A legacy client need not declare a tool name in headers.
        // Recheck the retained matching PersonalFull identities and exact
        // same connection without pretending a tool was selected yet.
        match receipt.observe_http_refusal(
            &store.connection,
            now,
            StoredHttpStage::PostOuter,
            "/mcp",
        ) {
            Ok(StoredGateObservation::Observed(
                RestrictionRefusalObservation::NoRefusalObserved,
            )) if matches!(receipt.metadata().scope(), Scope::PersonalFull) => (),
            _ => return Err(unavailable()),
        }
    }
    Ok(())
}

fn current_receipts(
    store: &ReadStore,
    outer: &VerifiedStoredToken<'_>,
    inner: &VerifiedStoredToken<'_>,
    now: f64,
    tool: PrimaryReadTool,
) -> Result<(), NativeReadReply> {
    // Resource operations do not run the legacy tool-tail restriction at
    // all, but still must retain the exact primary direct-personal POST
    // identities. The actual resource read gate follows in the snapshot.
    if tool.resource_uri().is_some() {
        return current_post_receipts(store, outer, inner, now);
    }
    current_tool_receipts(store, outer, inner, now, tool.name())
}

fn current_tool_receipts(
    store: &ReadStore,
    outer: &VerifiedStoredToken<'_>,
    inner: &VerifiedStoredToken<'_>,
    now: f64,
    name: &str,
) -> Result<(), NativeReadReply> {
    if outer.metadata() != inner.metadata() {
        return Err(forbidden());
    }
    for receipt in [outer, inner] {
        // This rechecks the exact stored token digest, current restrictions
        // and connection pointer. Negative gate completion is required in
        // addition to the prior positive verified PersonalFull match.
        match receipt.observe_mcp_tail_refusal(&store.connection, now, name) {
            Ok(StoredGateObservation::Observed(
                RestrictionRefusalObservation::NoRefusalObserved,
            )) if matches!(receipt.metadata().scope(), Scope::PersonalFull) => (),
            _ => return Err(unavailable()),
        }
    }
    Ok(())
}
