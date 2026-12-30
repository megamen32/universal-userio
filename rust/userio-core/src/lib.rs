//! Shared UserIO functional domain/command core. Pure data transformations
//! here do not authorize a principal, open a provider, or mutate storage.

pub mod command;
pub mod read_contract;
// Pure compact display of an already selected JSON result, no route.
pub mod mcp_compaction;

mod archive_wav;
mod archive_timeline;
mod connector_capabilities;
mod contact_projection;
mod context_budget;
mod draft_formatting;
mod delivery_command;
mod delivery_presentation;
mod limits;
mod mail_display;
pub mod delivery_state;
mod group_create_receipt;
pub mod peer_identity;
mod scheduling;
mod search_distance;
mod semantic_chunk;
pub mod source_projection;
mod source_projection_command;
mod question_acquire;
mod attachment_presentation;
mod telegram_member_readback;
pub mod poll_contract;
