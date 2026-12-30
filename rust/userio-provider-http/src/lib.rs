//! Native HTTP read effects for existing provider runtime bindings.
//! Source-only adapters; no account selection, login, credentials acquisition
//! or public request endpoint. Each adapter owns its fixed read operation.
pub mod matrix_gap;
pub mod whatsapp_queue;
pub mod sms_inbound;
