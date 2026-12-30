//! Pure shape and set projection of a connector's declared capabilities.
//! Selecting a connector, authorizing its account and any provider I/O
//! remain the responsibility of the existing registry.
use serde_json::{json, Value};
use std::collections::BTreeSet;

pub(crate) fn evaluate(input: &Value) -> Result<Value, &'static str> {
    if !crate::command::keys(input, &["capabilities"]) {
        return Err("invalid_request");
    }
    let Some(values) = input["capabilities"].as_array() else {
        return Ok(json!({"valid":false}));
    };
    let Some(capabilities) = values.iter().map(Value::as_str).collect::<Option<BTreeSet<_>>>() else {
        return Ok(json!({"valid":false}));
    };
    // Exact strings only: no renaming, trimming, case folding, or inferring
    // capabilities. Preserve the registry's existing duplicate collapse.
    Ok(json!({"valid":true,"capabilities":capabilities}))
}
