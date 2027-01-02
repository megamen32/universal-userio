//! Pure shape and set projection of a connector's declared capabilities.
//! Selecting a connector, authorizing its account and any provider I/O
//! remain the responsibility of the existing registry.
use serde_json::{json, Value};
use std::collections::BTreeSet;

pub(crate) fn evaluate(input: &Value) -> Result<Value, &'static str> {
    if !crate::command::keys(input, &["capabilities"]) {
        return Err("invalid_request");
    }
    let Some(capabilities) = declared_capabilities(&input["capabilities"]) else {
        return Ok(json!({"valid":false}));
    };
    // Exact strings only: no renaming, trimming, case folding, or inferring
    // capabilities. Preserve the registry's existing duplicate collapse.
    Ok(json!({"valid":true,"capabilities":capabilities}))
}

/// Existing exact string-set normalization, reused by scoped registry
/// discovery observations without invoking a command or synthesizing caps.
pub(crate) fn declared_capabilities(value: &Value) -> Option<BTreeSet<&str>> {
    value.as_array()?.iter().map(Value::as_str).collect()
}
