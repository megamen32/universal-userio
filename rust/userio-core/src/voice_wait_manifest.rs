//! Parse the existing operator-owned 30-phrase wait asset manifest.
//! The existing host owns the filesystem effects; this never opens a path.
use serde_json::Value;

pub fn parse_wait_manifest(content: &str) -> Result<Vec<(String, String)>, &'static str> {
    let value: Value = serde_json::from_str(content).map_err(|_| "invalid wait phrase manifest")?;
    let rows = value.as_array().ok_or("invalid wait phrase manifest")?;
    if rows.len() != 30 {
        return Err("expected 30 prerecorded wait phrases");
    }
    rows.iter().map(|row| {
        let text = row.get("text").and_then(Value::as_str).ok_or("invalid wait phrase text")?;
        let file = row.get("file").and_then(Value::as_str).ok_or("invalid wait phrase file")?;
        Ok((text.to_owned(),file.to_owned()))
    }).collect()
}

#[cfg(test)]
#[path = "voice_wait_manifest_tests.rs"]
mod tests;
