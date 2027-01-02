//! Private composition of the deployment-selected process database path.
//! As in legacy startup, the deployment controls the fixed process config.
//! Recheck path identities and SQLite's main path on the same connection;
//! this is not a defense against a malicious authorized directory writer or
//! an OS-level proof of an open fd. This does not infer owner admission,
//! public route, readiness, or a grant. Synthetic tests own their own files.
use super::ProcessSelectedReadStartup;
use crate::{
    core_read_dependency_plan::{CoreReadDependencyPlan, ReportedCoreReadFacts},
    core_read_schema::{ReadCoreSchemaFacts, ReadSchemaUnavailable},
    owner_read_router::OwnerGetReply,
    private_read_service::PrivateReadService,
    read_startup_config::{ReadDependencyState, ReadStartupConfig},
    read_startup_dependencies::{open_selected_read_dependencies, OpenedReadDependencies},
    verified_raw_read::VerifiedRawReadFact,
};
use std::{
    fs,
    os::unix::fs::MetadataExt,
    path::{Component, Path, PathBuf},
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum StartupCompositionError {
    ProvenanceUnavailable,
    SelectionMismatch,
    WorkingDirectoryUnavailable,
    UnsafePath,
    PathUnavailable,
    PathIdentityChanged,
    DatabaseUnavailable,
    OpenedPathMismatch,
    QueryOnlyUnavailable,
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct PathIdentity {
    device: u64,
    inode: u64,
    mode: u32,
    uid: u32,
    gid: u32,
}

/// Path custody witness of the deployment-selected process configuration,
/// never a path string or boolean supplied by a request. No public constructor.
struct ValidatedPath {
    absolute: PathBuf,
    ancestors_and_file: Vec<PathIdentity>,
}

struct TrustedStartupProvenance<'a> {
    // Bound to exact selected process configuration, not a second selection
    // with equal path text. Working directory is the process startup context,
    // never request supplied.
    selection: &'a ProcessSelectedReadStartup,
    working_directory: Option<PathBuf>,
    database: ValidatedPath,
    release: Option<ValidatedPath>,
}

/// The only production input to the low-level selected-path opener.
/// Private fields: only this composition can bind the verified selected
/// configuration to its revalidated database and optional release path.
/// This is not a readiness/owner proof and cannot be made from raw paths.
pub(in super::super) struct ValidatedSelectedStartup<'a> {
    config: &'a ReadStartupConfig,
    database: &'a Path,
    release: Option<&'a Path>,
}

impl<'a> ValidatedSelectedStartup<'a> {
    pub(in super::super) fn config(&self) -> &ReadStartupConfig {
        self.config
    }

    pub(in super::super) fn database(&self) -> &Path {
        self.database
    }

    pub(in super::super) fn release(&self) -> Option<&Path> {
        self.release
    }
}

struct PrivateOpenedStartup {
    dependencies: OpenedReadDependencies,
    diagnostic: CoreReadDependencyPlan,
    schema: Result<ReadCoreSchemaFacts, ReadSchemaUnavailable>,
}

/// Own the already selected and custody-checked read service for its lifetime.
/// Schema diagnostics stay attached to that same opened dependency, not a
/// second configuration/open. This is not a readiness or authority receipt.
///
/// ```compile_fail
/// use userio_read_store::NativeReadRuntimeHandle;
/// fn forge() -> NativeReadRuntimeHandle {
///     NativeReadRuntimeHandle::new("/fictional/path", "fictional-owner")
/// }
/// ```
pub struct NativeReadRuntimeHandle {
    service: PrivateReadService,
    search_text_coverage_cache: std::cell::RefCell<configured_search_admission::TextCoverageCache>,
    diagnostic: CoreReadDependencyPlan,
    schema: Result<ReadCoreSchemaFacts, ReadSchemaUnavailable>,
}

/// Single-use request ticket from the existing verified raw admission path.
/// The original request and exact runtime remain borrowed. No public factory,
/// fields, Clone/Copy/Default or path/principal input.
///
/// ```compile_fail
/// use userio_read_store::{NativeReadRuntimeHandle, NativeVerifiedReadRequest};
/// fn reuse(runtime: &NativeReadRuntimeHandle, ticket: NativeVerifiedReadRequest<'_, '_, '_>) {
///     let _ = runtime.serve_verified(Some(ticket));
///     let _ = runtime.serve_verified(Some(ticket));
/// }
/// ```
pub struct NativeVerifiedReadRequest<'s, 'a, 'r> {
    runtime: &'s NativeReadRuntimeHandle,
    fact: VerifiedRawReadFact<'a, 'r>,
}

/// Transport-independent response from the existing private read composer.
/// This is not a readiness signal or a general HTTP route.
#[derive(Debug, PartialEq)]
pub struct NativeReadReply {
    pub status: u16,
    pub body: serde_json::Value,
}

#[cfg(feature = "raw-http-transport")]
impl NativeReadReply {
    /// Reuse the proven release-only wire projection after the actual raw
    /// dispatcher returns its result. This pure serialization does not admit
    /// anything, read any file or establish release/readiness authority.
    pub fn runtime_release_wire_body(&self) -> Option<Vec<u8>> {
        use crate::verified_raw_read::private_read_response_parts::{
            runtime_parts, ReadResponseProjection,
        };
        match runtime_parts(OwnerGetReply::Handled {
            status: self.status,
            body: self.body.clone(),
        }) {
            ReadResponseProjection::Response(parts) => Some(parts.body),
            _ => None,
        }
    }

    /// Apply the existing exact analysis-policy wire projection to the
    /// already dispatched reply. Only its proven success/local error shapes
    /// are encoded. Generic authorization refusals remain unchanged.
    pub fn analysis_policy_wire_body(&self) -> Option<Vec<u8>> {
        use crate::verified_raw_read::private_read_response_parts::{
            analysis_policy_parts, ReadResponseProjection,
        };
        match analysis_policy_parts(OwnerGetReply::Handled {
            status: self.status,
            body: self.body.clone(),
        }) {
            ReadResponseProjection::Response(parts) => Some(parts.body),
            _ => None,
        }
    }

    /// Serialize only the existing four display capability booleans. This
    /// is an already dispatched response, never an effective capability or
    /// a receipt that another operation could consume as authority.
    pub fn capability_preferences_wire_body(&self) -> Option<Vec<u8>> {
        use crate::verified_raw_read::private_read_response_parts::{
            preference_parts, ReadResponseProjection,
        };
        match preference_parts(
            "capabilities",
            OwnerGetReply::Handled {
                status: self.status,
                body: self.body.clone(),
            },
        ) {
            ReadResponseProjection::Response(parts) => Some(parts.body),
            _ => None,
        }
    }

    /// Serialize only the three known exact legacy boolean preference
    /// envelopes. The already-dispatched values are display-only and never
    /// provide authorization. Unknown paths/extra fields refuse projection.
    pub fn boolean_preference_wire_body(&self, path: &str) -> Option<Vec<u8>> {
        use crate::verified_raw_read::private_read_response_parts::{
            preference_parts, ReadResponseProjection,
        };
        let key = match path {
            "/v1/preferences/reading" => "auto_read",
            "/v1/preferences/ai" => "paused",
            "/v1/preferences/send" => "send_enabled",
            _ => return None,
        };
        match preference_parts(
            key,
            OwnerGetReply::Handled {
                status: self.status,
                body: self.body.clone(),
            },
        ) {
            ReadResponseProjection::Response(parts) => Some(parts.body),
            _ => None,
        }
    }
}

impl NativeReadRuntimeHandle {
    /// Transfer the exact already-held activated-stage read descriptor into
    /// the existing read runtime. Every request still needs the ordinary
    /// independent credential and capability admission. No readiness grant.
    pub(crate) fn from_retained_stage_reader(store:crate::ReadStore)->Result<Self,StartupCompositionError> {
        let dependencies=OpenedReadDependencies::from_retained_stage(store)
            .map_err(|_|StartupCompositionError::QueryOnlyUnavailable)?;
        let schema=observe_selected_core_schema(&dependencies);
        let diagnostic=CoreReadDependencyPlan::from_reports(ReportedCoreReadFacts {
            store_and_schema:matches!(&schema,Ok(facts) if facts.issues().is_empty()),
            admission_boundary:false,same_store_read_effects:false,
        });
        PrivateOpenedStartup{dependencies,diagnostic,schema}.into_read_runtime()
    }
    pub(crate) fn retained_stage_store(&self)->&crate::ReadStore {self.service.store()}
    pub(crate) fn retained_stage_context_models(&self)->Option<&crate::context_model_labels::PublicContextModelLabels>{
        self.service.context_model_labels().ok()
    }

    /// Bind an existing verified admission decision (including refusals) to
    /// the already custody-checked opened runtime. The real producer of that
    /// decision remains absent; this private seam creates no authority.
    fn bind_verified_request<'s, 'a, 'r>(
        &'s self,
        fact: VerifiedRawReadFact<'a, 'r>,
    ) -> NativeVerifiedReadRequest<'s, 'a, 'r> {
        NativeVerifiedReadRequest {
            runtime: self,
            fact,
        }
    }

    /// The external consumer can only present the opaque ticket, not supply
    /// a new method/path/owner/capability or separately opened store. Consume
    /// it once and let the existing admission and read effects run unchanged.
    pub fn serve_verified(
        &self,
        request: Option<NativeVerifiedReadRequest<'_, '_, '_>>,
    ) -> NativeReadReply {
        use serde_json::json;
        let unavailable = || NativeReadReply {
            status: 503,
            body: json!({"error":"read service unavailable"}),
        };
        let Some(request) = request else {
            return unavailable();
        };
        if !std::ptr::eq(self, request.runtime) {
            return NativeReadReply {
                status: 403,
                body: json!({"error":"forbidden"}),
            };
        }
        let (method, raw_target, read) = request.fact.bound_request();
        match self
            .service
            .serve_concrete_owner_reads(method, raw_target, Some(request.fact), read)
        {
            OwnerGetReply::Handled { status, body } => NativeReadReply { status, body },
            OwnerGetReply::Unhandled => unavailable(),
        }
    }

    fn service(&self) -> &PrivateReadService {
        &self.service
    }

    fn diagnostic(&self) -> &CoreReadDependencyPlan {
        &self.diagnostic
    }

    fn schema(&self) -> Result<&ReadCoreSchemaFacts, ReadSchemaUnavailable> {
        self.schema.as_ref().map_err(|error| *error)
    }

    fn dependency_state(&self) -> ReadDependencyState {
        ReadDependencyState::Unverified
    }
}

impl PrivateOpenedStartup {
    fn dependencies(&self) -> &OpenedReadDependencies {
        &self.dependencies
    }

    fn diagnostic(&self) -> &CoreReadDependencyPlan {
        &self.diagnostic
    }

    /// Observed schema of the reviewed core read tables, not general
    /// runtime schema, authority, bound effects, or readiness.
    fn schema(&self) -> Result<&ReadCoreSchemaFacts, ReadSchemaUnavailable> {
        self.schema.as_ref().map_err(|error| *error)
    }

    fn dependency_state(&self) -> ReadDependencyState {
        ReadDependencyState::Unverified
    }

    /// Consuming handoff into the existing private service. There is no
    /// second path lookup/open, no raw-path constructor, and no inferred
    /// owner admission. Recheck connection-local restrictions before transfer;
    /// losing them cannot become a successful private service construction.
    fn into_read_runtime(self) -> Result<NativeReadRuntimeHandle, StartupCompositionError> {
        let db = &self.dependencies.store().connection;
        let unavailable = |_| StartupCompositionError::QueryOnlyUnavailable;
        let query_only: bool = db
            .query_row("PRAGMA query_only", [], |row| row.get(0))
            .map_err(unavailable)?;
        if !query_only || !db.is_readonly("main").map_err(unavailable)? {
            return Err(StartupCompositionError::QueryOnlyUnavailable);
        }
        // A selected startup owns exactly its one main database. Do not
        // carry unexpected attached databases through a private handoff.
        let attachments: i64 = db
            .query_row(
                "SELECT count(*) FROM pragma_database_list WHERE name NOT IN ('main','temp')",
                [],
                |row| row.get(0),
            )
            .map_err(unavailable)?;
        if attachments != 0 {
            return Err(StartupCompositionError::OpenedPathMismatch);
        }
        Ok(NativeReadRuntimeHandle {
            service: PrivateReadService::from_opened(self.dependencies),
            search_text_coverage_cache: Default::default(),
            diagnostic: self.diagnostic,
            schema: self.schema,
        })
    }
}

/// Preserve absolute/relative Python configuration selection. A trusted
/// working directory is required to resolve relative selections, with no
/// environment/cwd lookup. Reject parent traversal instead of normalizing a
/// potentially untrusted path, and never resolve symlinks by canonicalizing.
fn absolute_selection(
    selected: &Path,
    working_directory: Option<&Path>,
) -> Result<PathBuf, StartupCompositionError> {
    let joined = if selected.is_absolute() {
        selected.to_owned()
    } else {
        let cwd = working_directory
            .filter(|cwd| cwd.is_absolute())
            .ok_or(StartupCompositionError::WorkingDirectoryUnavailable)?;
        cwd.join(selected)
    };
    let mut path = PathBuf::new();
    for component in joined.components() {
        match component {
            Component::RootDir | Component::Normal(_) => path.push(component.as_os_str()),
            Component::CurDir => (),
            _ => return Err(StartupCompositionError::UnsafePath),
        }
    }
    if !path.is_absolute() || path.parent().is_none() {
        return Err(StartupCompositionError::UnsafePath);
    }
    Ok(path)
}

fn inspect_path(path: &Path) -> Result<Vec<PathIdentity>, StartupCompositionError> {
    let mut prefix = PathBuf::new();
    let mut chain = Vec::new();
    let components: Vec<_> = path.components().collect();
    for (index, component) in components.iter().enumerate() {
        prefix.push(component.as_os_str());
        let meta =
            fs::symlink_metadata(&prefix).map_err(|_| StartupCompositionError::PathUnavailable)?;
        let final_component = index + 1 == components.len();
        if (final_component && !meta.is_file()) || (!final_component && !meta.is_dir()) {
            return Err(StartupCompositionError::UnsafePath);
        }
        chain.push(PathIdentity {
            device: meta.dev(),
            inode: meta.ino(),
            mode: meta.mode(),
            uid: meta.uid(),
            gid: meta.gid(),
        });
    }
    Ok(chain)
}

fn revalidate(
    selected: &Path,
    cwd: Option<&Path>,
    proof: &ValidatedPath,
) -> Result<PathBuf, StartupCompositionError> {
    let path = absolute_selection(selected, cwd)?;
    if path.as_os_str() != proof.absolute.as_os_str() {
        return Err(StartupCompositionError::SelectionMismatch);
    }
    if inspect_path(&path)? != proof.ancestors_and_file {
        return Err(StartupCompositionError::PathIdentityChanged);
    }
    Ok(path)
}

/// Observe the same read-only connection under an actual SQLite read
/// snapshot. query_only is a connection-local constraint, not a persistent
/// DB write, migration, admission, or a caller-supplied boolean.
fn observe_selected_core_schema(
    dependencies: &OpenedReadDependencies,
) -> Result<ReadCoreSchemaFacts, ReadSchemaUnavailable> {
    let store = dependencies.store();
    let db = &store.connection;
    let unavailable = |_| ReadSchemaUnavailable::MetadataUnavailable;
    if !db.is_readonly("main").map_err(unavailable)? {
        return Err(ReadSchemaUnavailable::MainNotReadOnly);
    }
    let query_only: bool = db
        .query_row("PRAGMA query_only", [], |r| r.get(0))
        .map_err(unavailable)?;
    if !query_only {
        return Err(ReadSchemaUnavailable::MetadataUnavailable);
    }
    let snapshot = db.unchecked_transaction().map_err(unavailable)?;
    let observed = store.inspect_core_read_schema();
    snapshot.commit().map_err(unavailable)?;
    observed
}

fn compose_startup(
    selection: &ProcessSelectedReadStartup,
    proof: Option<TrustedStartupProvenance<'_>>,
) -> Result<PrivateOpenedStartup, StartupCompositionError> {
    // The configuration-bound pathname witness precedes any SQLite open.
    // The witness is consumed once, never a request-supplied path.
    let proof = proof.ok_or(StartupCompositionError::ProvenanceUnavailable)?;
    if !std::ptr::eq(selection, proof.selection) {
        return Err(StartupCompositionError::SelectionMismatch);
    }
    let config = selection.config();
    let cwd = proof.working_directory.as_deref();
    // Reject SQLite URI/memory selections before rebasing a relative path;
    // a trusted file named :memory: is not the selected non-file database.
    if config
        .database_path()
        .to_str()
        .is_none_or(|text| text == ":memory:" || text.starts_with("file:"))
    {
        return Err(StartupCompositionError::UnsafePath);
    }
    let database = revalidate(config.database_path(), cwd, &proof.database)?;
    // Release identity is optional. Do not even look up an unproved release
    // path (including the absent-only default). Invalid proof is unavailable
    // metadata, not a reason to block the actual core DB open.
    let release = config
        .release_file()
        .zip(proof.release.as_ref())
        .and_then(|(path, fact)| revalidate(path, cwd, fact).ok());

    // Same low-level read-only SQLite open, no creation/migration or schema
    // readiness claim. A header/open success alone is not schema verification.
    let paths = ValidatedSelectedStartup {
        config,
        database: &database,
        release: release.as_deref(),
    };
    let mut dependencies = open_selected_read_dependencies(&paths)
        .map_err(|_| StartupCompositionError::DatabaseUnavailable)?;

    // Verify the exact opened connection's main filename. Still require the
    // existing configuration-bound pathname witness; SQLite reports a path, not fd
    // inode identity. Recheck the validated path chain after this observation.
    let observed: String = dependencies
        .store()
        .connection
        .query_row(
            "SELECT file FROM pragma_database_list WHERE name='main'",
            [],
            |r| r.get(0),
        )
        .map_err(|_| StartupCompositionError::OpenedPathMismatch)?;
    if Path::new(&observed).as_os_str() != database.as_os_str() {
        return Err(StartupCompositionError::OpenedPathMismatch);
    }
    revalidate(config.database_path(), cwd, &proof.database)?;
    if release.is_some()
        && config
            .release_file()
            .zip(proof.release.as_ref())
            .is_none_or(|(path, fact)| revalidate(path, cwd, fact).is_err())
    {
        dependencies.discard_release_identity();
    }

    // On this newly opened private connection, forbid even temporary
    // writes before probing schema. This PRAGMA changes connection state
    // only; the low-level existing open used by other callers is unchanged.
    let db = &dependencies.store().connection;
    db.execute_batch("PRAGMA query_only=ON;")
        .map_err(|_| StartupCompositionError::QueryOnlyUnavailable)?;
    let query_only: bool = db
        .query_row("PRAGMA query_only", [], |r| r.get(0))
        .map_err(|_| StartupCompositionError::QueryOnlyUnavailable)?;
    if !query_only
        || !db
            .is_readonly("main")
            .map_err(|_| StartupCompositionError::QueryOnlyUnavailable)?
    {
        return Err(StartupCompositionError::QueryOnlyUnavailable);
    }

    let schema = observe_selected_core_schema(&dependencies);
    // Recheck the witnessed database identity after the schema
    // observation, not just the preceding SQLite header/path query.
    revalidate(config.database_path(), cwd, &proof.database)?;
    let diagnostic = CoreReadDependencyPlan::from_reports(ReportedCoreReadFacts {
        store_and_schema: matches!(&schema, Ok(facts) if facts.issues().is_empty()),
        admission_boundary: false,
        same_store_read_effects: false,
    });
    Ok(PrivateOpenedStartup {
        dependencies,
        diagnostic,
        schema,
    })
}

/// Native startup uses the same fixed deployment-selected config and cwd as
/// legacy build_service. No HTTP/request path may call this private entry with
/// raw path input. Capture the existing pathname witness, then revalidate it
/// before/after the read-only SQLite open, and retain every schema/connection
/// check. This proves neither owner identity nor a new permission.
pub(super) fn compose_process_read_runtime(
    selection: &ProcessSelectedReadStartup,
) -> Result<NativeReadRuntimeHandle, StartupCompositionError> {
    let config = selection.config();
    if config
        .database_path()
        .to_str()
        .is_none_or(|text| text == ":memory:" || text.starts_with("file:"))
    {
        return Err(StartupCompositionError::UnsafePath);
    }
    let working_directory = std::env::current_dir().ok();
    let witness = |selected: &Path| -> Result<ValidatedPath, StartupCompositionError> {
        let absolute = absolute_selection(selected, working_directory.as_deref())?;
        let ancestors_and_file = inspect_path(&absolute)?;
        Ok(ValidatedPath {
            absolute,
            ancestors_and_file,
        })
    };
    let database = witness(config.database_path())?;
    // Release identity is optional, exactly as before. If unavailable, the
    // selected database remains usable for private read-only schema checks.
    let release = config.release_file().and_then(|path| witness(path).ok());
    let provenance = TrustedStartupProvenance {
        selection,
        working_directory,
        database,
        release,
    };
    compose_read_runtime(selection, Some(provenance))
}

/// The configuration witness is consumed once and all existing path, SQLite
/// and schema checks run before a private service can exist.
fn compose_read_runtime(
    selection: &ProcessSelectedReadStartup,
    proof: Option<TrustedStartupProvenance<'_>>,
) -> Result<NativeReadRuntimeHandle, StartupCompositionError> {
    compose_startup(selection, proof)?.into_read_runtime()
}

// Dedicated dormant writer descriptor path; no SQLite writer or readiness.
#[allow(dead_code)]
#[path = "writer_startup_descriptor.rs"]
mod writer_startup_descriptor;
pub(crate) use writer_startup_descriptor::{migration_stage_file_matches, migration_stage_scalar_owned};
#[cfg(all(
    target_os = "linux",
    target_pointer_width = "64",
    any(target_env = "gnu", target_env = "musl"),
    feature = "audited-writer-sqlite"
))]
pub(crate) use writer_startup_descriptor::audited_writer_sqlite_compiled_check;

#[path = "read_configured_metadata.rs"]
mod configured_metadata;
pub(crate) use configured_metadata::{
    ConfiguredSourceCursorReceipt, ConfiguredWebhookMetadataReceipt, DirectWebhookMetadataReceipt,
};

#[cfg(feature = "raw-http-transport")]
pub(super) fn configured_metadata_target_supported(raw_target: &str) -> bool {
    configured_metadata::configured_metadata_target_supported(raw_target)
}

#[path = "read_configured_search_admission.rs"]
mod configured_search_admission;

#[cfg(test)]
#[path = "read_trusted_startup_composition_tests.rs"]
pub(super) mod tests;

// Exact private ordinary primary MCP receive/dispatch. No listener activation.
#[cfg(feature = "raw-http-transport")]
#[path = "primary_mcp_admission.rs"]
mod primary_mcp_admission;

#[cfg(all(
    target_os = "linux",
    target_pointer_width = "64",
    any(target_env = "gnu", target_env = "musl"),
    feature = "audited-writer-sqlite"
))]
pub(crate) use writer_startup_descriptor::rehearse_restored_writer_stage;

#[cfg(all(
    target_os = "linux", target_pointer_width = "64", any(target_env = "gnu", target_env = "musl"),
    feature = "audited-writer-sqlite", feature = "raw-http-transport"
))]
pub(crate) use writer_startup_descriptor::{activate_restored_writer_stage, ActivatedPrimaryStage};

#[cfg(all(
    target_os = "linux", target_pointer_width = "64", any(target_env = "gnu", target_env = "musl"),
    feature = "audited-writer-sqlite", feature = "raw-http-transport"
))]
pub(super) use primary_mcp_admission::serve_staged_primary_pending;
