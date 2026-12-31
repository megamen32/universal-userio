//! Candidate read-side SQLite effect layer for the standalone Rust UserIO
//! service. No listeners, credentials, provider operations, or write authority.
//! Authentication/capability admission remains outside this crate until an
//! exact service principal adapter is implemented and reviewed.

use rusqlite::{Connection, OpenFlags};
use std::{path::Path, time::Duration};

// Private fixed index migration stage; global marker awaits writable owner phase proof.
#[allow(dead_code)]
mod sqlite_index_overhead_migration;
// Private additive workspace flag stage; the later policy phase remains separate.
#[allow(dead_code)]
mod workspace_events_additive_migration;
// Private fixed empty later workspace batches table/index, no grouping.
#[allow(dead_code)]
mod workspace_batches_base_schema;
// Private fixed empty claim/log schema only; no claims or activation.
#[allow(dead_code)]
mod workspace_claims_base_schema;
#[path = "auto_reply_schema.rs"]
mod auto_reply_schema;
#[path = "auto_reply_rule_mutation.rs"]
mod auto_reply_rule_mutation;
// Private proven negative-only workspace migration subset; no marker or grant.
#[allow(dead_code)]
mod workspace_policy_negative_migration;
// Unactivated exact legacy workspace eligibility calculation candidate.
#[allow(dead_code)]
mod workspace_eligibility_candidate;
// Unactivated constructor workspace event backfill candidate projection.
#[allow(dead_code)]
mod workspace_event_backfill_candidate;
// Unactivated composition of exact legacy workspace policy proposals.
#[allow(dead_code)]
mod workspace_policy_proposal_compose;
// Unactivated exact initial Telegram peer recovery proposal.
#[allow(dead_code)]
mod legacy_telegram_peer_recovery;
// Unactivated exact legacy conversation metadata classification proposal.
#[allow(dead_code)]
mod legacy_conversation_kind_proposal;
// Unactivated retained-owner wrapper for existing historical key planner.
#[allow(dead_code)]
mod historical_key_retained_projection;
mod accounts;
mod conversation_identity;
// Local-only mutation; awaits the exact operation-admitted writable runtime.
#[allow(dead_code)]
mod conversation_delete_local;
mod conversations;
// Private existing secretary stored job read; no service admission or dispatch.
#[allow(dead_code)]
mod secretary_store_read;
// Private fixed secretary startup migration, no active writable runtime.
#[allow(dead_code)]
mod secretary_schema_migration;
// Private rollback-only ordinary startup prefix observation.
#[allow(dead_code)]
mod ordinary_schema_prefix;
// Unactivated fixed reconciliation lease table metadata; no lease operation.
#[allow(dead_code)]
mod reconciliation_lease_base_schema;
// Unactivated fixed task mandate and operation schema metadata only.
#[allow(dead_code)]
mod task_mandate_operations_base_schema;
// Unactivated fixed initial auth schema DDL, no credential or owner rows.
#[allow(dead_code)]
mod auth_base_schema;
// Unactivated fixed identity/rules and enrollment/routes base metadata.
#[allow(dead_code)]
mod identity_rule_route_base_schema;
// Private rollback-only exact relative base subset; no complete startup.
#[allow(dead_code)]
mod ordinary_base_order_observation;
// Unactivated ordinary legacy recognition and copy projection plan.
#[allow(dead_code)]
mod legacy_ordinary_conversion_plan;
// Unactivated fixed typed WAL checkpoint policy; no checkpoint execution.
#[allow(dead_code)]
mod wal_checkpoint_policy;
// Unactivated deterministic SQLite text scalar for isolated fixtures.
#[allow(dead_code)]
mod search_text_udf;
// Unactivated fixed derived message trigger schema block.
#[allow(dead_code)]
mod search_message_triggers;
// Unactivated fixed phone alias table schema; no alias row access.
#[allow(dead_code)]
mod phone_alias_base_schema;
// Private fixed empty contact address alias schema, no mapping or activation.
#[allow(dead_code)]
mod contact_address_alias_base_schema;
// Unactivated fixed ordinary base table creation; no writable initializer.
#[allow(dead_code)]
mod ordinary_message_base_schema;
// Unactivated fixed empty workspace policy base schema.
#[allow(dead_code)]
mod workspace_policy_base_schema;
// Private fixed empty triage schema; no operation or activation.
#[allow(dead_code)]
mod workspace_triage_base_schema;
// Private primary MCP stored list body, no authority or route activation.
#[allow(dead_code)]
mod mcp_channels_list;
mod mcp_channels_read_plain;
mod mcp_literal_contact;
mod mcp_account_onboarding;
mod mcp_stored_messenger_history;
// Private inbox page and exact association absence proof only.
#[allow(dead_code)]
mod mcp_inbox_list;
mod cursor_reads;
mod message_history;
mod message_reads;
// Private caller-owned ordinary message schema DDL, not read-only startup.
#[allow(dead_code)]
mod message_read_schema_migration;
mod message_outbox_receipt_schema;
// Private caller-owned additive attachment metadata DDL, no media effects.
#[allow(dead_code)]
mod attachment_metadata_schema_migration;
// Private caller-owned ordinary state metadata DDL only.
#[allow(dead_code)]
mod telegram_state_schema_migration;
// Unactivated fixed additive draft schema; isolated caller-owned transaction.
#[allow(dead_code)]
mod draft_schema_migration;
// Private fixed contact and draft CREATE only, no runtime activation.
#[allow(dead_code)]
mod contact_draft_base_schema;
// Private fixed account/preference CREATE only, no values or admission.
#[allow(dead_code)]
mod account_preference_base_schema;
// Private fixed empty settings schema, no values/model/provider or activation.
#[allow(dead_code)]
mod ai_search_settings_base_schema;
// Private fixed reconciliation events table/index schema only.
#[allow(dead_code)]
mod reconciliation_events_base_schema;
// Private fixed draft context/reply-origin schema; no effects.
#[allow(dead_code)]
mod draft_context_base_schema;
// Private fixed summary schema only; no contents, maintenance or activation.
#[allow(dead_code)]
mod conversation_summary_base_schema;
// Private fixed empty webhook schema; no values or delivery.
#[allow(dead_code)]
mod webhook_settings_base_schema;
// Private pure summary anchor ordering; no row/content access or activation.
#[allow(dead_code)]
mod summary_anchor_order;
// Private empty search document/FTS structure; no markers or activation.
#[allow(dead_code)]
mod search_document_base_schema;
// Private fixed empty semantic V1 schema only, no vectors or activation.
#[allow(dead_code)]
mod semantic_v1_base_schema;
// Private existing contact document triggers; no initial population or activation.
#[allow(dead_code)]
mod contact_search_triggers;
mod conversation_schema_migration;
// Private local reconciliation pagination hint, never delivery evidence.
#[allow(dead_code)]
mod telegram_delivery_hint;
// Next-release captured VK read projection, no dispatcher or authority.
#[allow(dead_code)]
mod vk_captured_adapter;
#[allow(dead_code)]
mod sms_read_adapter;
pub mod whatsapp_captured_read;
pub mod whatsapp_queue_read;
#[cfg(unix)]
pub mod himalaya_read_process;
pub mod email_imap_read;
#[cfg(feature = "gmail-native-imap")]
#[allow(dead_code)]
pub(crate) mod gmail_imap_wire;
#[cfg(any(feature = "gmail-native-imap", feature = "gmail-native-smtp",feature="yandex-native-provider-config"))]
#[allow(dead_code)]
mod gmail_tls_context;
#[cfg(feature = "gmail-native-smtp")]
#[allow(dead_code)]
pub(crate) mod gmail_smtp_wire;
#[cfg(feature = "gmail-native-imap")]
#[allow(dead_code)]
pub(crate) mod gmail_connected_mime;
pub mod email_rfc822_decode;
#[allow(dead_code)]
mod sms_read_sdk_bridge;
#[allow(dead_code)]
mod vk_connector_v1_bridge;
// Private ordinary stored history selection; no complete detail route or authority.
#[allow(dead_code)]
mod ordinary_stored_history;
mod owner_read_service;
mod owner_read_router;
mod primary_write_transaction;
mod primary_draft_status;
mod primary_draft_mutation;
mod primary_approved_replay;
#[cfg(feature = "whatsapp-native-draft-send")]
mod primary_whatsapp_send;
#[cfg(feature = "sms-native-draft-send")]
mod primary_sms_send;
#[cfg(any(feature = "whatsapp-native-draft-send",feature = "sms-native-draft-send"))]
mod primary_original_send_state;
// Private binding-independent public account effect; no provider authority.
#[allow(dead_code)]
mod owner_account_read_effects;
// Private release identity projection, awaiting trusted startup/admission.
#[allow(dead_code)]
mod runtime_identity;
// Private startup file adapter; no actual runtime composition.
#[allow(dead_code)]
mod runtime_identity_file;
// Private request composition; no public listener or authority adapter.
#[allow(dead_code)]
mod private_read_http;
// Private target parser; no listener or request admission wiring.
#[allow(dead_code)]
mod private_read_target;
// Private non-authority OAuth discovery and response bytes; no route.
#[allow(dead_code)]
mod oauth_public_response;
// Pure post-verification web-session projection; no parser, hash or admission.
#[allow(dead_code)]
mod web_session_projection;
// Private cookie digest selection; no verified-match constructor or admission.
#[allow(dead_code)]
mod web_session_cookie;
// Unactivated bridge transaction plan, no consume or session creation.
#[allow(dead_code)]
mod web_ticket_redemption_plan;
// Unactivated pure authorization-code exchange eligibility/consume plan.
#[allow(dead_code)]
mod oauth_code_exchange_plan;
#[cfg(test)]
mod oauth_client_read_fixture_tests;
// Private verified direct owner facts; no credential boundary or listener.
#[allow(dead_code)]
mod verified_read_admission;
// Test-only logout/named token revocation oracle, no writes.
#[cfg(test)]
mod private_revocation_plan_contract;
// Unactivated pure OAuth refresh lifecycle plan.
#[allow(dead_code)]
mod oauth_refresh_plan;
// Private lexical normalization only; no verified authority or listener.
#[allow(dead_code)]
mod bearer_header_text;
// Private selection of parsed headers; no credential verification or grant.
#[allow(dead_code)]
mod request_credential_selection;
// Private stage ordering only; actual trusted adapters remain mandatory.
#[allow(dead_code)]
mod principal_resolution;
// Private configured credential comparison in the authority-owned crate.
#[allow(dead_code)]
mod configured_auth_match;
// Private configured-match identity observation, no owner admission.
#[allow(dead_code)]
mod configured_owner_principal;
// Startup policy selection only; no authority or listener activation.
#[allow(dead_code)]
mod auth_startup_config;
// Private credential stage composition, not admission.
#[allow(dead_code)]
mod http_credential_dispatch;
// Private planning only; no verified visitor adapter or admission.
#[allow(dead_code)]
mod anonymous_visitor_plan;
// Private existing-visitor reuse transaction; no creation or admission.
#[allow(dead_code)]
mod visitor_reuse_effect;
// Unactivated stored bearer verification and shared digest.
#[allow(dead_code)]
mod private_token_digest;
// Test-only pure issuance/transaction receipt oracle, no actual write.
#[cfg(test)]
mod private_issuance_plan_contract;
#[allow(dead_code)]
mod private_stored_token;
// Private password comparison only; no verified authority or login effects.
#[allow(dead_code)]
mod password_verification;
// Private consent-binding checks only, no action/route activation.
#[allow(dead_code)]
mod question_consent_binding;
// Private OAuth display/preflight plans, no authorization or effects.
#[allow(dead_code)]
mod oauth_consent_preflight;
// Private raw request composition; no public listener or credential admission.
#[allow(dead_code)]
mod verified_raw_read;
// Private composition of already-opened read dependencies and verified facts.
#[allow(dead_code)]
mod private_read_service;
// Existing incoming profile-share display metadata only, no grant authority.
#[allow(dead_code)]
mod profile_share_metadata;
// Private concrete list/accounts effects, no phone or public listener.
#[allow(dead_code)]
mod concrete_owner_read_service;
// Pure workspace policy response; trusted snapshot adapter remains absent.
#[allow(dead_code)]
mod workspace_chat_policy;
// Existing owner-wide workspace cursor page; no route or claim.
#[allow(dead_code)]
mod workspace_events_read;
// Typed request normalization, no independent admission or active route.
#[allow(dead_code)]
mod workspace_draft_request;
// Private scoped workspace policy reader, no AI or listener authority.
#[allow(dead_code)]
mod workspace_chat_policy_reader;
mod workspace_automatic_preflight;
mod workspace_automatic_preflight_contract;
// Explicit startup configuration only; not a readiness or authority adapter.
#[allow(dead_code)]
mod read_startup_config;
// Uncalled process-selected non-secret startup inputs, not authority.
#[allow(dead_code)]
mod read_process_startup;

/// Necessary compiled SQLite metadata check for the audited native build.
/// This is intentionally not an owner/writer receipt or deployment approval.
/// It takes no inputs, touches no database and cannot enable the runtime.
#[cfg(all(
    target_os = "linux",
    target_pointer_width = "64",
    any(target_env = "gnu", target_env = "musl"),
    feature = "audited-writer-sqlite"
))]
pub fn audited_writer_sqlite_compiled_check() -> bool {
    read_process_startup::trusted_composition::audited_writer_sqlite_compiled_check()
}

pub use read_process_startup::{read_current_process_startup, ProcessSelectedReadStartup};
#[cfg(all(unix, feature = "raw-http-transport"))]
pub use read_process_startup::raw_configured_transport::{
    NativeConfiguredDispatchRequest, NativeConfiguredMetadataTransport, NativeConfiguredRequest, NativeWebSessionReply, NativePhoneAudioReply,
};
#[cfg(all(unix,feature="raw-http-transport",target_os="linux",target_pointer_width="64",any(target_env="gnu",target_env="musl"),feature="audited-writer-sqlite"))]
pub(crate) use read_process_startup::raw_configured_transport::{read_expiring_owner_get_credential,same_writer_expiring_owner_get_credential,read_delete_draft_credential,same_writer_delete_draft_credential,read_patch_draft_credential,same_writer_patch_draft_credential,read_prepare_credential,same_writer_prepare_credential,read_local_create_credential,same_writer_local_create_credential,read_personal_send_credential,same_writer_personal_send_credential,read_local_read_credential,same_writer_local_read_credential};
// Pure reported read-core prerequisites; never a readiness transition.
#[allow(dead_code)]
mod core_read_dependency_plan;
// Metadata-only required core read schema facts on a read-only connection.
#[allow(dead_code)]
mod core_read_schema;
// Unactivated fixed contact name migration; caller-owned isolated transaction only.
#[allow(dead_code)]
mod contact_names_schema_migration;
// Private startup dependency opening; no readiness or listener transition.
#[allow(dead_code)]
mod read_startup_dependencies;
mod writer_connection_policy;
// Internal already-admitted search routing metadata read.
#[allow(dead_code)]
mod search_routing;
// Private indexed text-only candidate page, no final result or fallback.
#[allow(dead_code)]
mod search_exact_page;
// Private authorized indexed attachment arm; never a public search route.
#[allow(dead_code)]
mod search_attachment_exact;
// Synthetic one-snapshot UNION/paging oracle; excluded from runtime.
#[cfg(test)]
mod search_exact_union_contract;
// Private live scoped display reread; term/timestamp revalidation required.
#[allow(dead_code)]
mod search_final_rows;
// Private exact live text revalidation; trusted normalizer still required.
#[allow(dead_code)]
mod search_exact_revalidation;
// Private bounded scoped fuzzy candidate pages; no search route.
#[allow(dead_code)]
mod search_fuzzy_page;
#[allow(dead_code)]
mod search_fuzzy_deadline;
#[allow(dead_code)]
mod search_fuzzy_revalidation;
#[allow(dead_code)]
mod search_coverage_projection;
// Private search request parameters; unsupported match modes remain refused.
#[allow(dead_code)]
mod search_request_params;
mod conversation_search_exact;
// Private exact text-only search composition, no public route or fallback.
#[allow(dead_code)]
mod search_exact_composition;
#[allow(dead_code)]
mod search_private_entry;
mod search_relational_base_schema;
// Private fixed empty semantic V2 schema only, no activation.
#[allow(dead_code)]
mod semantic_v2_base_schema;
// Private fixed semantic trigger registration only; no worker or activation.
#[allow(dead_code)]
mod semantic_trigger_stage;
// Private pure bounded semantic queue decisions; no worker or effect.
#[allow(dead_code)]
mod semantic_queue_reconcile_plan;
mod search_backfill_private_plan;
// Private pure semantic priority/tail batch plan, no indexing effects.
#[allow(dead_code)]
mod semantic_backfill_batch_plan;
#[cfg(test)]
mod search_exact_bench;
// Private already-admitted owner list read effects.
#[allow(dead_code)]
mod owner_list_read_effects;
// Private context preference projection; trusted runtime model facts still required.
#[allow(dead_code)]
mod owner_context_preference;
mod summary_retention_private_plan;
// Public label startup snapshot only; no model, environment or credential access.
#[allow(dead_code)]
mod context_model_labels;
mod phone_history_legacy_policy;
mod draft_expiry_effect;
// Disposable draft edit composition is a synthetic test only.
#[cfg(test)]
mod draft_edit_effect;
// Direct existing body-only edit and separately committed expiry.
#[allow(dead_code)]
mod draft_edit_store;
// Disposable test-only distinct DELETE, never a production writer.
#[cfg(test)]
mod draft_delete_contract;
// Direct existing local conditional draft removal; no route activation.
#[allow(dead_code)]
mod draft_delete_store;
// Existing local status-only rejection, no route activation.
#[allow(dead_code)]
mod draft_rejection_store;
// Private pre-provider MAX nonce pin, awaiting operation-admitted writer.
#[allow(dead_code)]
mod draft_max_nonce_pin;
// Existing first-write draft context snapshot persistence.
#[allow(dead_code)]
mod draft_context_bind;
// Private pre-provider WhatsApp original attempt pin; existing admitted writer only.
#[allow(dead_code)]
mod draft_whatsapp_connector_pin;
// Existing ordinary text-only proposed draft INSERT.
#[allow(dead_code)]
mod draft_add_text;
// Store-only ordinary text idempotency, no active public route.
#[allow(dead_code)]
mod draft_prepare_store;
// Private pending list projection after separate verified owner-wide expiry.
#[allow(dead_code)]
mod pending_draft_list;
// Read-only existing draft notification selection, not an external effect.
#[allow(dead_code)]
mod draft_notification_read;
// Separate browser acknowledgement marker, no active writable runtime.
#[allow(dead_code)]
mod draft_browser_mark;
// Private poll observation effect; no writable runtime composition.
#[allow(dead_code)]
mod poll_observation_effect;
mod poll_observation_base_schema;
mod call_audio_projection;
// Private phone audio eligibility and archive metadata; no recording availability.
#[allow(dead_code)]
mod phone_audio_candidate;
#[allow(dead_code)]
mod phone_archive_manifest;
#[allow(dead_code)]
mod phone_archive_receipt;
#[allow(dead_code)]
mod phone_archive_receipt_decoder;
#[allow(dead_code)]
mod phone_archive_claim_decoder;
#[cfg(unix)]
mod phone_archive_read;
#[cfg(unix)]
pub use phone_archive_read::NativePhoneAudioStream;
mod phone_history_response;
mod phone_history_handler;
mod phone_history_admission;
mod read_state_effect;
mod read_contract;
pub use conversation_identity::ConversationIdentity;
pub use cursor_reads::ReadCursor;
// Opaque native boundary types only; actual custody and admission issuers
// remain mandatory and private, with no public construction or active route.
#[cfg(unix)]
pub use read_process_startup::trusted_composition::{
    NativeReadReply, NativeReadRuntimeHandle, NativeVerifiedReadRequest,
};

/// An already-admitted owner, not a credential and not a new auth mechanism.
/// The crate-private constructor is reserved for the future actual admission
/// adapter. There is deliberately no default-user or public string-to-owner API.
pub struct AdmittedOwner<'a>(&'a str);

impl<'a> AdmittedOwner<'a> {
    pub(crate) fn from_admission(user_id: &'a str) -> Option<Self> {
        if user_id.is_empty() {
            None
        } else {
            Some(Self(user_id))
        }
    }

    pub(crate) fn user_id(&self) -> &str {
        self.0
    }
}

/// Read-only connection to the existing SQLite schema. Never creates a
/// database, migrates tables, or loads a credential. Actual production
/// composition is deliberately absent.
pub struct ReadStore {
    pub(crate) connection: Connection,
}

impl ReadStore {
    pub fn open_read_only(path: &Path) -> rusqlite::Result<Self> {
        let connection = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        // Match the existing Python store's default wait for a busy database.
        // Future service composition must pass its validated configured value
        // if it differs; this candidate does not read process environment.
        connection.busy_timeout(Duration::from_secs(30))?;
        Ok(Self { connection })
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn report_linked_sqlite_version() {
        let version = rusqlite::version();
        assert!(!version.is_empty());
        println!("read-store linked SQLite version: {version}");
    }
}

// Private login challenge plan; no verification effect or route activation.
#[allow(dead_code)]
mod login_challenge_plan;

// Private synthetic prepare contract only.
#[cfg(test)]
mod draft_prepare_contract;

// Separate synthetic MAX task-reply metadata (no activation).
#[cfg(test)]
mod max_task_reply_fixture;

// Explicit draft approval prerequisite, never executes approval.
#[cfg(test)]
mod draft_approval_prerequisite;

// Legacy no-snapshot HTTP approval preflight only.
#[cfg(test)]
mod http_draft_approve_prerequisite;

// Test-only committed historical approval replay metadata.
#[cfg(test)]
mod draft_approved_replay_fixture;

// Test-only exact read-only draft counter-read (no expiry effect).
#[cfg(test)]
mod draft_status_fixture;

// Test-only private stored reconciliation history fields.
#[cfg(test)]
mod draft_delivery_history_fixture;

// Private pure semantic status projection; no readiness or authority.
#[allow(dead_code)]
mod semantic_status_projection;

// Private pure semantic checkpoint candidate; never advances storage.
#[allow(dead_code)]
mod semantic_checkpoint_frontier;
// Private pure legacy semantic index counter projection; no effects.
#[allow(dead_code)]
mod semantic_index_result_reduction;

// Private pure semantic resume ranges; never skips without observed ACK.
#[allow(dead_code)]
mod semantic_chunk_resume_plan;

// Private pure semantic state candidates, not state writes or readiness.
#[allow(dead_code)]
mod semantic_state_transition_candidate;

// Private nonphone key metadata lookup; native ingress caller missing.
#[allow(dead_code)]
mod conversation_key_read;
// Private phone-key metadata decision; no lookup or routing authority.
#[allow(dead_code)]
mod phone_key_fallback_selection;
// Private exact contact-address alias metadata; admitted ingress caller missing.
#[allow(dead_code)]
mod contact_address_alias_read;

// Private inbound observation ordering; no identity creation or routing.
#[allow(dead_code)]
mod inbound_conversation_resolution;

// Private dashboard create key candidate; no identifier or state creation.
#[allow(dead_code)]
mod create_conversation_key_candidate;

// Private inbound key occupancy metadata; no writer or ingress admission.
#[allow(dead_code)]
mod inbound_message_key_occupancy;

// Exact ordinary inbound SQL and metadata projection shared by the configured writer.
mod inbound_message_mutation_source;

// Private attachment upsert statement and metadata proposal, no writer.
#[allow(dead_code)]
mod attachment_upsert_source;

// Private post-ingest presentation/time proposal; no writer or body access.
#[allow(dead_code)]
mod conversation_refresh_proposal;
// Private per-message/late-insert summary invalidation candidates; no delete.
#[allow(dead_code)]
mod summary_invalidation_candidates;

// Private local read-through candidate; no read marks or provider effects.
#[allow(dead_code)]
mod local_read_through_candidate;

// Private single local mark-seen metadata candidate; no writer or route.
#[allow(dead_code)]
mod local_mark_seen_candidate;
// Private latest incoming selection metadata, no body/reply authority.
#[allow(dead_code)]
mod latest_incoming_message_metadata;
// Private message metadata ambiguity selection; body and caller unavailable.
#[allow(dead_code)]
mod message_metadata_ambiguity_read;

// Private owner outgoing metadata after anchor; no body/reply authority.
#[allow(dead_code)]
mod owner_messages_after_metadata;

// Private pre-token bounded context metadata window, no body or model.
#[allow(dead_code)]
mod bounded_context_metadata_window;

// Private final context budget over observed lexical metadata; no content access.
#[allow(dead_code)]
mod bounded_context_final_budget;

// Private exact body-empty metadata wire from retained observations.
#[allow(dead_code)]
mod bounded_context_metadata_wire;

// Shared fixed finite Python float serialization, no new authority.
mod python_float_wire;

// Private retained context metadata descriptor wire producer.
#[allow(dead_code)]
mod bounded_context_descriptor_producer;

// Fixed migration helpers may recognize only the scope produced by the
// private retained staged WAL transaction. No public writer access.
fn migration_stage_file_matches(db: &Connection) -> bool {
    #[cfg(unix)]
    {
        read_process_startup::trusted_composition::migration_stage_file_matches(db)
    }
    #[cfg(not(unix))]
    {
        let _ = db;
        false
    }
}

// Exact fixed schema effects may additionally continue an already admitted,
// rollback-only ordinary snapshot after its known rename. This predicate
// never replaces the file-only commit/custody guard.
fn migration_stage_effect_matches(db: &Connection) -> bool {
    migration_stage_file_matches(db) || ordinary_base_order_observation::rollback_snapshot_matches(db)
}

// Exact function registration retained by the private stage runner; no
// arbitrary pre-existing function is accepted as owned.
fn migration_stage_scalar_owned(db: &Connection) -> bool {
    #[cfg(unix)]
    { read_process_startup::trusted_composition::migration_stage_scalar_owned(db) }
    #[cfg(not(unix))]
    { let _ = db; false }
}

#[cfg(all(
    target_os = "linux",
    target_pointer_width = "64",
    any(target_env = "gnu", target_env = "musl"),
    feature = "audited-writer-sqlite"
))]
/// Explicit closed-backup staged rehearsal. Does not select a live database,
/// grant writer rights, or finish a migration. Never invokes a listener.
pub fn rehearse_restored_writer_stage(
    backup: &Path,
    expected_digest: &str,
    stage_directory: &Path,
    evidence_directory: &Path,
) -> Result<serde_json::Value, &'static str> {
    read_process_startup::trusted_composition::rehearse_restored_writer_stage(
        backup, expected_digest, stage_directory, evidence_directory,
    )
}

mod ai_settings_public;

mod owner_personal_token_list;
