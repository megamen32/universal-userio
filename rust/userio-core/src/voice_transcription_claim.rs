//! Durable post-call submission decisions under the original archive lock.
//! Validated manifest identity and actual process start remain caller-owned.
use serde_json::{json, Value};

const MAX_ATTEMPTS: u64 = 3;

fn unit(call: &str) -> String {
    format!("agentcall-transcribe@{call}.service")
}
fn canonical_call(call: &str) -> bool {
    call.len() == 36
        && call.bytes().enumerate().all(|(i, b)| {
            if matches!(i, 8 | 13 | 18 | 23) {
                b == b'-'
            } else {
                matches!(b,b'0'..=b'9'|b'a'..=b'f')
            }
        })
}
fn bound(call: &str, job: &Value) -> bool {
    job.get("callId").and_then(Value::as_str) == Some(call)
        && job.get("unit").and_then(Value::as_str) == Some(unit(call).as_str())
}
fn attempts(job: &Value, default: u64) -> Result<u64, &'static str> {
    match job.get("submitAttempts") {
        None => Ok(default),
        Some(value) => value.as_u64().ok_or("invalid transcription submit attempt"),
    }
}

pub fn reserve_voice_transcription(
    call: &str,
    previous: Option<Value>,
) -> Result<(bool, Value), &'static str> {
    if !canonical_call(call) {
        return Err("invalid transcription call");
    }
    let mut job = match previous {
        Some(job) => {
            if !job.is_object() {
                return Err("invalid transcription claim");
            }
            if job.get("status").and_then(Value::as_str) != Some("SUBMIT_FAILED") {
                return Ok((false, job));
            }
            if !bound(call, &job) {
                return Err("transcription claim identity mismatch");
            }
            if attempts(&job, 1)? >= MAX_ATTEMPTS {
                return Ok((false, job));
            }
            job
        }
        None => json!({"callId":call,"unit":unit(call),"submitAttempts":0}),
    };
    let next = attempts(&job, 0)? + 1;
    job["submitAttempts"] = json!(next);
    job["status"] = json!("QUEUED");
    Ok((true, job))
}

pub fn fail_voice_transcription(
    call: &str,
    mut current: Value,
    attempt: u64,
    reason: &str,
) -> Option<Value> {
    if !canonical_call(call)
        || !bound(call, &current)
        || current.get("status").and_then(Value::as_str) != Some("QUEUED")
        || current.get("submitAttempts").and_then(Value::as_u64) != Some(attempt)
        || !(1..=MAX_ATTEMPTS).contains(&attempt)
    {
        return None;
    }
    current["status"] = json!("SUBMIT_FAILED");
    current["error"] = json!(reason);
    Some(current)
}

/// Reconcile the worker's already persisted terminal result, never submit STT.
pub fn complete_voice_transcription(
    call: &str,
    mut job: Value,
    result: &Value,
) -> Result<Value, &'static str> {
    if !canonical_call(call)
        || !job.is_object()
        || job.get("callId").and_then(Value::as_str) != Some(call)
        || result.get("callId").and_then(Value::as_str) != Some(call)
        || !matches!(
            result.get("status").and_then(Value::as_str),
            Some("COMPLETE" | "INCOMPLETE")
        )
    {
        return Err("transcription terminal identity or status mismatch");
    }
    let status = job.get("status").and_then(Value::as_str).unwrap_or("");
    let retain_error = matches!(status, "SUBMIT_FAILED" | "COMPLETE");
    let previous_error = job.as_object_mut().unwrap().remove("error");
    if retain_error {
        if let Some(error) = previous_error.filter(|v| v.as_str().is_some_and(|s| !s.is_empty())) {
            job.as_object_mut()
                .unwrap()
                .entry("submissionError")
                .or_insert(error);
        }
    }
    job["status"] = result["status"].clone();
    if let Some(error) = result
        .get("error")
        .filter(|v| v.as_str().is_some_and(|s| !s.is_empty()))
    {
        job["error"] = error.clone();
    }
    Ok(job)
}

#[cfg(test)]
mod tests {
    use super::*;
    const CALL: &str = "123e4567-e89b-12d3-a456-426614174003";
    #[test]
    fn exact_claim_and_failure_only_original_attempt() {
        let (start, mut job) = reserve_voice_transcription(CALL, None).unwrap();
        assert!(start);
        for n in 1..=3 {
            assert_eq!(job["submitAttempts"], json!(n));
            assert_eq!(
                reserve_voice_transcription(CALL, Some(job.clone())).unwrap(),
                (false, job.clone())
            );
            assert!(fail_voice_transcription(CALL, job.clone(), n + 1, "IOError").is_none());
            let failed = fail_voice_transcription(CALL, job, n, "IOError").unwrap();
            let (retry, next) = reserve_voice_transcription(CALL, Some(failed)).unwrap();
            assert_eq!(retry, n < 3);
            job = next;
        }
        let mut foreign = job;
        foreign["unit"] = json!("foreign");
        assert!(reserve_voice_transcription(CALL, Some(foreign)).is_err());
    }
    #[test]
    fn actual_terminal_job_preserves_submission_error_and_rejects_foreign_result() {
        let job = json!({"callId":CALL,"unit":unit(CALL),"status":"SUBMIT_FAILED","error":"OldSubmitError","submitAttempts":2});
        let result = json!({"callId":CALL,"status":"INCOMPLETE","error":"InterruptedJob"});
        let completed = complete_voice_transcription(CALL, job.clone(), &result).unwrap();
        assert_eq!(completed["submissionError"], "OldSubmitError");
        assert_eq!(completed["error"], "InterruptedJob");
        assert_eq!(completed["submitAttempts"], 2);
        let mut foreign = result;
        foreign["callId"] = json!("foreign");
        assert!(complete_voice_transcription(CALL, job, &foreign).is_err());
    }
}
