//! Native HTTP read effects for existing provider runtime bindings.
//! Source-only adapters; no account selection, login, credentials acquisition
//! or public request endpoint. Each adapter owns its fixed read operation.
pub mod matrix_gap;
pub mod matrix_original_timeline;
pub mod sms_inbound;
pub mod sms_original_status;
pub mod whatsapp_queue;
pub mod whatsapp_original_status;
pub mod whatsapp_text_send;
pub mod vk_history;
pub mod telegram_source_reply;
pub mod telegram_reconcile;

// Pure semantic HTTP endpoint and untrusted bounded response contract.
pub mod semantic_endpoint_contract;

#[cfg(feature = "semantic-custom-ca")]
pub mod semantic_tls_contract;

mod http_endpoint_shape;
mod registry_http_config;
#[cfg(feature = "semantic-custom-ca")]
pub mod semantic_http_agent;

pub mod matrix_text_send;

pub mod sms_text_send;
pub mod voice_stt_http;
pub mod voice_tts_http;
pub mod voice_llm_http;
