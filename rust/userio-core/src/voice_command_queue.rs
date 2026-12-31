//! Existing private per-call running-command queue. No command execution or
//! owner authority; the caller retains the actual locked state and result.
use serde_json::Value;

fn job(value: &Value) -> bool {
    value
        .get("id")
        .and_then(Value::as_str)
        .is_some_and(|id| !id.is_empty())
        && value.get("heard").and_then(Value::as_str).is_some()
}
fn queue(value: Value) -> Result<Vec<Value>, &'static str> {
    match value {
        Value::Array(items) if items.len() <= 5 && items.iter().all(job) => Ok(items),
        _ => Err("invalid voice command queue"),
    }
}

pub fn append_voice_command(value: Value, added: Value) -> Result<Value, &'static str> {
    let mut items = queue(value)?;
    if !job(&added) {
        return Err("invalid voice command");
    }
    items.push(added);
    if items.len() > 5 {
        items.remove(0);
    }
    Ok(Value::Array(items))
}

pub fn complete_voice_command(
    value: Value,
    expected: &Value,
) -> Result<Option<Value>, &'static str> {
    let mut items = queue(value)?;
    if !job(expected) {
        return Err("invalid voice command");
    }
    if items.first() != Some(expected) {
        return Ok(None);
    }
    items.remove(0);
    Ok(Some(Value::Array(items)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn exact_head_and_last_five() {
        let mut jobs = json!([]);
        for n in 0..6 {
            jobs =
                append_voice_command(jobs, json!({"id":n.to_string(),"heard":"fixture"})).unwrap();
        }
        assert_eq!(jobs.as_array().unwrap().len(), 5);
        assert!(
            complete_voice_command(jobs.clone(), &json!({"id":"0","heard":"fixture"}))
                .unwrap()
                .is_none()
        );
        assert!(
            complete_voice_command(jobs.clone(), &json!({"id":"1","heard":"different"}))
                .unwrap()
                .is_none()
        );
        let next = complete_voice_command(jobs, &json!({"id":"1","heard":"fixture"}))
            .unwrap()
            .unwrap();
        assert_eq!(next[0]["id"], "2");
    }
}
