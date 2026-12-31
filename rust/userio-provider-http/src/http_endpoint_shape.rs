//! Shared private native URL shape source (no network or authority).
#[path = "../../userio-core/src/registry_http_endpoint_shape.rs"]
mod shared;
pub(crate) use shared::{registry_endpoint_shape, valid_read_endpoint};
