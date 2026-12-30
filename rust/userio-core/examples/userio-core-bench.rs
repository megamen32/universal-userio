//! Standalone prepared pure-command benchmark, not a production server.
//! Only the same synthetic v1 message/contact/search envelopes are admitted.
//! No Python runtime, FFI, provider, credentials, database or network access.
use serde_json::{json, Value};
use std::collections::BTreeSet;
use std::fs::File;
use std::hint::black_box;
use std::io::{self, Read, Write};
use std::time::Instant;

const MAX_BYTES: u64 = 64 * 1024 * 1024;
const MAX_REQUESTS: usize = 4096;
const MAX_REPEAT: usize = 100;

fn invalid() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        "invalid synthetic benchmark fixture",
    )
}

fn exact_keys(v: &Value, keys: &[&str]) -> bool {
    v.as_object()
        .is_some_and(|o| o.len() == keys.len() && keys.iter().all(|k| o.contains_key(*k)))
}

fn validate_workload(v: &Value) -> io::Result<(&str, &[Value])> {
    if !exact_keys(v, &["version", "family", "requests"]) || v["version"].as_u64() != Some(1) {
        return Err(invalid());
    }
    let family = v["family"].as_str().ok_or_else(invalid)?;
    let operations: &[&str] = match family {
        "message" => &["message.project_author", "message.project_source"],
        "contact" => &["contact.telegram_projection"],
        "search" => &[
            "search.fts_terms",
            "search.fuzzy_score",
            "search.edit_distance",
        ],
        _ => return Err(invalid()),
    };
    let requests = v["requests"].as_array().ok_or_else(invalid)?;
    if requests.is_empty() || requests.len() > MAX_REQUESTS {
        return Err(invalid());
    }
    let mut ids = BTreeSet::new();
    for request in requests {
        let id = request["request_id"].as_str().ok_or_else(invalid)?;
        if !exact_keys(request, &["version", "request_id", "operation", "input"])
            || request["version"].as_u64() != Some(1)
            || id.is_empty()
            || id.chars().count() > 512
            || !ids.insert(id)
            || request["operation"]
                .as_str()
                .is_none_or(|op| !operations.contains(&op))
        {
            return Err(invalid());
        }
    }
    Ok((family, requests))
}

fn elapsed_ns(start: Instant) -> u64 {
    u64::try_from(start.elapsed().as_nanos()).unwrap_or(u64::MAX)
}

fn run(bytes: &[u8], repeat: usize) -> io::Result<Value> {
    if bytes.len() as u64 > MAX_BYTES || !(1..=MAX_REPEAT).contains(&repeat) {
        return Err(invalid());
    }
    let mut parse_ns = Vec::with_capacity(repeat);
    let mut execute_ns = Vec::with_capacity(repeat);
    let mut serialize_ns = Vec::with_capacity(repeat);
    let mut report_family = String::new();
    let mut report_count = 0;
    let mut last = Vec::new();

    for iteration in 0..repeat {
        // Each sample includes JSON decode and the same fixture validation.
        // File read and outer JSON report output are included only in the
        // externally measured complete process wall time/RSS.
        let start = Instant::now();
        let workload: Value = serde_json::from_slice(bytes).map_err(|_| invalid())?;
        let (family, requests) = validate_workload(&workload)?;
        parse_ns.push(elapsed_ns(start));

        let start = Instant::now();
        let results: Vec<Value> = requests
            .iter()
            .map(userio_core::command::execute_pure)
            .collect();
        execute_ns.push(elapsed_ns(start));

        let start = Instant::now();
        let encoded = serde_json::to_vec(&results).map_err(|_| invalid())?;
        black_box(&encoded);
        serialize_ns.push(elapsed_ns(start));
        drop(encoded);

        if iteration + 1 == repeat {
            report_family = family.to_owned();
            report_count = requests.len();
            last = results;
        }
    }
    Ok(json!({
        "version":1,"family":report_family,"request_count":report_count,"repeat":repeat,
        "parse_ns":parse_ns,"execute_ns":execute_ns,"serialize_ns":serialize_ns,"outputs":last,
    }))
}

fn main() -> io::Result<()> {
    let mut args = std::env::args_os().skip(1);
    let path = args.next().ok_or_else(invalid)?;
    let repeat = args
        .next()
        .and_then(|arg| arg.to_str()?.parse::<usize>().ok())
        .ok_or_else(invalid)?;
    if args.next().is_some() || !(1..=MAX_REPEAT).contains(&repeat) {
        return Err(invalid());
    }
    let mut bytes = Vec::new();
    File::open(path)?
        .take(MAX_BYTES + 1)
        .read_to_end(&mut bytes)?;
    let result = run(&bytes, repeat)?;
    let mut writer = io::stdout().lock();
    serde_json::to_writer(&mut writer, &result).map_err(|_| invalid())?;
    writer.write_all(b"\n")?;
    writer.flush()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request(id: &str, operation: &str, input: Value) -> Value {
        json!({"version":1,"request_id":id,"operation":operation,"input":input})
    }

    #[test]
    fn exact_order_correlation_and_refused_inputs_survive_repeats() {
        let requests = vec![
            request(
                "first",
                "contact.telegram_projection",
                json!({"account_ref":"telegram:fixture","requested_username":"fixture",
                       "result":{"peer_id":"123","username":"fixture","name":" синтетика 😀 "}}),
            ),
            request(
                "second",
                "contact.telegram_projection",
                json!({"account_ref":"telegram:fixture","requested_username":"fixture",
                       "result":{"peer_id":"0","username":"fixture"}}),
            ),
            request("third", "contact.telegram_projection", json!({})),
        ];
        let bytes =
            serde_json::to_vec(&json!({"version":1,"family":"contact","requests":requests}))
                .unwrap();
        let report = run(&bytes, 3).unwrap();
        assert_eq!(report["request_count"], 3);
        assert_eq!(report["repeat"], 3);
        for key in ["parse_ns", "execute_ns", "serialize_ns"] {
            assert_eq!(report[key].as_array().unwrap().len(), 3);
            assert!(report[key]
                .as_array()
                .unwrap()
                .iter()
                .all(|v| v.as_u64().is_some()));
        }
        assert_eq!(
            report["outputs"],
            json!([
                {"version":1,"request_id":"first","ok":true,"result":{"valid":true,"peer_id":"123","username":"fixture","display_name":"синтетика 😀"}},
                {"version":1,"request_id":"second","ok":true,"result":{"valid":false}},
                {"version":1,"request_id":"third","ok":false,"error":{"code":"invalid_request"}}
            ])
        );
    }

    #[test]
    fn refuses_unsupported_family_duplicate_ids_and_outside_bounds() {
        let request = request("same", "search.fts_terms", json!({"tokens":["fixture"]}));
        let fixtures = [
            json!({"version":1,"family":"contact","requests":[request.clone()]}),
            json!({"version":1,"family":"search","requests":[request.clone(),request.clone()]}),
            json!({"version":1,"family":"search","requests":[]}),
            json!({"version":1,"family":"search","requests":[request.clone()],"extra":true}),
        ];
        for fixture in fixtures {
            assert!(run(&serde_json::to_vec(&fixture).unwrap(), 1).is_err());
        }
        let bytes =
            serde_json::to_vec(&json!({"version":1,"family":"search","requests":[request]}))
                .unwrap();
        assert!(run(&bytes, 0).is_err());
        assert!(run(&bytes, MAX_REPEAT + 1).is_err());
        assert!(run(b"not-json", 1).is_err());
    }
}
