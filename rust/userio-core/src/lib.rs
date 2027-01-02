//! Shared UserIO functional domain/command core. Pure data transformations
//! here do not authorize a principal, open a provider, or mutate storage.

pub mod command;
pub mod read_contract;
pub mod read_startup_paths;
// Pure compact display of an already selected JSON result, no route.
pub mod mcp_compaction;
// Private restricted route gates only; no principal construction or admission.
#[allow(dead_code)]
mod restricted_route_policy;
// Pure negative-only observation surface for the receipt-owning read-store.
// No principal, route admission or capability constructors are exported.
pub use restricted_route_policy::{
    observe_stored_http_refusal, observe_stored_mcp_refusal, HttpRestrictionRefusal,
    RestrictionRefusalObservation, StoredHttpStage, StoredRestrictionScope,
};
// Full live-page identity plan remains internal; pure row shape has a selected
// command boundary, with no store effect or authority.
#[allow(dead_code)]
mod live_history_identity_plan;
// Internal pure display projection; no dispatcher activation.
#[allow(dead_code)]
mod search_presentation;
// Internal prepared search result projections; no dispatcher activation.
#[allow(dead_code)]
mod search_hit_projection;
// Private search display composition only; no dispatcher activation.
#[allow(dead_code)]
pub mod search_hit_composition;
// Private normalized lexical preparation; unsupported unindexed path refuses.
#[allow(dead_code)]
pub mod search_normalized_terms;
// Private lexical tail; raw NFKC/full casefold remain external.
#[allow(dead_code)]
mod search_lexical_tail;
// Private pinned Unicode15 normalization, no dispatcher activation.
#[allow(dead_code)]
mod search_casefold_table;
#[allow(dead_code)]
pub mod search_raw_normalize;
pub mod auto_reply_keyword;
#[allow(dead_code)]
mod search_score;
// Private bounded fuzzy ranking; actual complete page evidence required.
#[allow(dead_code)]
mod search_fuzzy_rank;
// Narrow pure live-score reuse across the internal read-store crate.
pub use search_fuzzy_rank::matches_ranked_fuzzy_distance;
mod search_fuzzy_coordinator;
// Pure driver over scoped index batches; output is untrusted candidate metadata.
pub mod search_fuzzy_driver;
// Internal accessible HTML event projection; tokenizer not activated.
#[allow(dead_code)]
mod search_html_text;
// Bounded private HTML tokenizer subset; unsupported syntax refuses.
#[allow(dead_code)]
mod search_html_lexer;
// Private provider display classifier pinned to Python Unicode categories.
#[allow(dead_code)]
mod search_provider_link;
// Internal live-page validation; no command or route until reviewed integration.
#[allow(dead_code)]
mod live_history_header;

mod archive_wav;
mod archive_timeline;
mod connector_capabilities;
mod connector_person_profile;
mod connector_registry_config_metadata;
pub use connector_registry_config_metadata::{validate_registry_config_shape, exact_registry_http_entry_limits};
// Shared pure comparison only; never a verifier or permission.
pub mod ascii_compare;
// Unactivated inbound configured-credential match and route contract.
#[allow(dead_code)]
mod inbound_auth_contract;
mod inbox_envelope_metadata;
mod inbox_attachment_descriptors;
mod inbox_content_normalization;
mod inbox_envelope;
mod telegram_direct_frame;
mod telegram_terminal_missed;
mod telegram_worker_lifecycle;
pub use telegram_worker_lifecycle::TelegramConnectorRpc;
mod telegram_native_event;
pub mod telegram_passive_projection;
mod telegram_event_date;
mod telegram_event_message_metadata;
mod telegram_event_observations;
mod telegram_source_readback;
// Narrow response-only observation; the private configured transport owns scope.
pub use telegram_source_readback::{observe_registered_telegram_capability, RegisteredTelegramCapabilityObservation};
mod telegram_replay_version;
mod telegram_replay_readback;
mod telegram_replay_prior;
pub mod contact_projection;
mod context_budget;
mod question_phone_dialogue;
mod matrix_call_lifecycle;
// Existing pure token-prefix calculation for private repository planning.
pub use context_budget::{allocate_tokens, estimated_tokens, prefix_for_tokens, select_suffix};
mod draft_formatting;
// Next-release ordinary adapter modules: compiled, not selected by a route.
#[allow(dead_code)]
mod email_read_adapter;
#[allow(dead_code)]
mod matrix_adapter_core;
mod matrix_connected_metadata;
mod named_dot_route;
mod voice_incoming_frame;
mod voice_secretary_call_readback;
pub use voice_secretary_call_readback::voice_secretary_call_readback;
mod voice_engine_plan;
pub use voice_engine_plan::{voice_engine_plan,VoiceEnginePlan};
mod voice_worker_boot_route;
pub use voice_worker_boot_route::{VoiceWorkerBootRoute,VoiceWorkerBootKey};
mod voice_question_utterance;
pub use voice_question_utterance::VoiceQuestionUtterance;
mod voice_question_admission;
pub use voice_question_admission::voice_question_admission;
mod voice_question_readback;
pub use voice_question_readback::voice_question_readback;
mod voice_question_receipt;
pub use voice_question_receipt::{voice_question_receipt,QuestionTalkEvidence};
mod voice_question_custody;
pub use voice_question_custody::VoiceQuestionCustody;
mod voice_terminal_plan;
pub use voice_terminal_plan::voice_terminal_plan;
mod voice_event_subscribers;
pub use voice_event_subscribers::VoiceEventSubscribers;
mod voice_vad_detector;
pub use voice_vad_detector::VoiceVadDetector;
mod voice_recognition_quality;
pub use voice_recognition_quality::voice_recognition_quality;
mod voice_hangup_request;
pub use voice_hangup_request::voice_hangup_request;
mod voice_reasoning_mode;
pub use voice_reasoning_mode::voice_reasoning_mode;
mod voice_recognition_batch;
pub use voice_recognition_batch::{voice_recognition_batch, RecognitionBatch, RecognitionReceipt};
mod voice_turn_stream_state;
pub use voice_turn_stream_state::VoiceTurnStreamState;
mod voice_speech_chunk_budget;
pub use voice_speech_chunk_budget::VoiceSpeechChunkBudget;
mod voice_phrase_boundary;
pub use voice_phrase_boundary::voice_phrase_cut;
mod voice_sdk_prompt;
pub use voice_sdk_prompt::{voice_sdk_prompt_plan,VoiceSdkPromptPlan};
mod voice_sdk_turn_lifecycle;
pub use voice_sdk_turn_lifecycle::VoiceSdkTurnLifecycle;
mod voice_command_queue;
pub use voice_command_queue::{append_voice_command,complete_voice_command};
mod voice_transcription_segments;
pub use voice_transcription_segments::{recognized_voice_segments,VoiceProviderSegment,VoiceTranscriptSegment};
mod voice_transcription_chunk;
pub use voice_transcription_chunk::{VoiceTranscriptionCursor, voice_digital_silence};
mod voice_transcription_claim;
pub use voice_transcription_claim::{reserve_voice_transcription, fail_voice_transcription, complete_voice_transcription};
mod voice_recording_close;
pub use voice_recording_close::VoiceRecordingClose;
mod voice_turn_playback_gate;
pub use voice_turn_playback_gate::VoiceTurnPlaybackGate;
mod voice_session_policy;
pub use voice_session_policy::{voice_session_policy, VoiceSessionPolicy};
mod voice_control_dispatch;
pub use voice_control_dispatch::{decode_control_request,validate_voice_transport_frame,decode_matrix_crypto_response};
mod voice_incoming_media;
mod voice_recognition_state;
pub use voice_recognition_state::RecognitionState;
pub use voice_incoming_media::IncomingMedia;
mod voice_gateway_lifecycle;
mod voice_prepared_registry;
mod voice_playback_packetizer;
pub use voice_playback_packetizer::PlaybackPacketizer;
mod voice_wait_manifest;
pub use voice_wait_manifest::parse_wait_manifest;
mod voice_fixed_assets;
pub use voice_fixed_assets::FixedSpeechCache;
mod voice_speech_pcm;
mod voice_resample;
pub use voice_resample::{resample as resample_voice_pcm, RateState as VoiceRateState};
pub use voice_speech_pcm::quality as voice_pcm_quality;
mod voice_speech_wav;
pub use voice_speech_wav::{decode_wave as decode_speech_wav, WavError as VoiceWavError};

pub use voice_prepared_registry::{OriginPoll, PreparedCallMetadata, PreparedCallRegistry, PreparedEntry, PreparedPeer, PreparedRegistryError, PreparedRoute};
pub use voice_gateway_lifecycle::{VoiceGatewayLifecycle, VoiceLifecycleError, VoiceLifecycleStatus};
pub use voice_incoming_frame::{decode_observed_incoming_caller, FrameError as VoiceIncomingFrameError};
pub mod matrix_connected_ingress;
mod matrix_sync_traversal;
pub mod matrix_bound_gap;
#[allow(dead_code)]
mod whatsapp_read_adapter;
mod whatsapp_original_readback;
mod matrix_original_readback;
pub use whatsapp_read_adapter::{project_captured_whatsapp_chats, project_captured_whatsapp_history, project_captured_whatsapp_message, ProjectionError as WhatsAppProjectionError};
#[allow(dead_code)]
mod adapter_read_sdk;
pub mod sms_message_projection;
pub mod sms_gateway_inbound;
#[allow(dead_code)]
pub mod sms_native_history;
pub mod sms_gateway_http_transport;
pub mod sms_gateway_timestamp;
pub use adapter_read_sdk::{project_sms_sender_summaries, SmsChatSummary};
#[allow(dead_code)]
mod gmail_poll_adapter;
pub mod gmail_role_aliases;
#[allow(dead_code)]
mod yandex_messenger_adapter_core;
mod telemost_archive_resume;
mod telemost_watch_tracks;
mod telemost_stop_receipt;
mod matrix_inbound_intake;
#[allow(dead_code)]
mod telemost_metadata_adapter;
#[allow(dead_code)]
mod telemost_metadata_http_bridge;
#[allow(dead_code)]
mod telegram_sdk_read;
#[allow(dead_code)]
mod telegram_whatsapp_sdk;
// Existing stateful SDK read port for already-bound WhatsApp queue effects.
pub use telegram_whatsapp_sdk::{
    read_whatsapp, SdkChatId as WhatsAppSdkChatId,
    SdkReadRequest as WhatsAppSdkReadRequest, SdkReadResult as WhatsAppSdkReadResult,
};
pub use whatsapp_read_adapter::{
    BridgeDrain as WhatsAppBridgeDrain, ReadChannel as WhatsAppReadChannel,
    ReadError as WhatsAppReadError,
};
#[allow(dead_code)]
mod telegram_whatsapp_projection_commands;
mod max_catalog_projection;
mod vk_message_text;
mod vk_ingestion_metadata;
mod vk_registered_catchup;
#[allow(dead_code)]
mod dion_history_adapter;
mod chatgpt_body_projection;
#[allow(dead_code)]
mod dion_history_connector_v1;
#[allow(dead_code)]
mod matrix_yandex_adapter_commands;
#[allow(dead_code)]
mod mail_read_sdk_bridge;
pub mod native_email_read;
pub mod native_himalaya_read;
pub mod native_himalaya_sender;
pub mod draft_edit_transition;
pub mod draft_rejection_transition;
mod delivery_command;
mod delivery_presentation;
mod limits;
mod mail_display;
pub mod delivery_state;
mod group_create_receipt;
pub mod peer_identity;
// Private historical metadata proposal only; no migration or admission.
#[allow(dead_code)]
mod historical_workspace_identity_plan;
// Narrow pure metadata projection surface, never access or migration authority.
pub use historical_workspace_identity_plan::{
    project_historical_keys, HistoricalKeyFacts, HistoricalKeyProjection, HistoricalKeyProjectionError,
};
mod scheduling;
mod search_distance;
pub use search_distance::fuzzy_score;
mod semantic_chunk;
// Pure embedding-response identity and normalization, no provider or route.
pub mod semantic_embedding_response;
// Pure model-specific query formatting and opaque single-query request shape.
pub mod semantic_embedding_request;
// Untrusted semantic candidate response metadata; no admission or provider.
pub mod semantic_qdrant_response;
// Untrusted candidate vs current metadata decisions, no authority or effects.
pub mod semantic_live_candidate;
pub mod source_projection;
mod source_projection_command;
mod question_acquire;
mod attachment_presentation;
mod chat_export_caption;
mod telegram_member_readback;
pub mod poll_contract;

pub mod poll_observation;

// Pure primary MCP frame preflight; no authenticated tool admission.
pub mod primary_mcp_transport;

// Pure primary MCP read argument normalization, no authenticated dispatch.
pub mod primary_mcp_arguments;
