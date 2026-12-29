//! Shared UserIO functional domain/command core. Pure data transformations
//! here do not authorize a principal, open a provider, or mutate storage.

pub mod command;
pub mod read_contract;

mod context_budget;
mod draft_formatting;
mod delivery_command;
mod delivery_presentation;
pub mod delivery_state;
pub mod peer_identity;
mod search_distance;
pub mod source_projection;
mod source_projection_command;
