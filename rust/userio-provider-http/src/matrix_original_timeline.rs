//! Existing original Matrix transaction readback: fixed account/whoami,
//! sync cursor and bounded room history GET. No arbitrary path, send or ACK.
use crate::matrix_gap::{
    encode, MatrixGapRunner, MatrixHttpError, MatrixHttpRequest, MatrixHttpResponse,
};
use serde_json::{json, Map, Value};
use std::{io::Read, time::Duration};
use url::Url;

const LIMIT: usize = 100;
const MAX_BODY: usize = 1024 * 1024;
const TIMEOUT: Duration = Duration::from_secs(12);

struct OriginalRunner;
impl MatrixGapRunner for OriginalRunner {
    fn fetch(
        &mut self,
        req: &MatrixHttpRequest,
        token: &str,
    ) -> Result<MatrixHttpResponse, MatrixHttpError> {
        let agent = ureq::AgentBuilder::new()
            .timeout(req.timeout)
            .redirects(0)
            .build();
        let response = match agent
            .get(&req.url)
            .set("Authorization", &format!("Bearer {token}"))
            .call()
        {
            Ok(response) => response,
            Err(ureq::Error::Status(status, _)) if (300..400).contains(&status) => {
                return Err(MatrixHttpError::RedirectRefused)
            }
            Err(ureq::Error::Status(status, _)) => return Err(MatrixHttpError::HttpStatus(status)),
            Err(ureq::Error::Transport(_)) => return Err(MatrixHttpError::Transport),
        };
        let status = response.status();
        let mut body = Vec::new();
        response
            .into_reader()
            .take(MAX_BODY as u64 + 1)
            .read_to_end(&mut body)
            .map_err(|_| MatrixHttpError::Transport)?;
        Ok(MatrixHttpResponse { status, body })
    }
}

fn fetch(
    runner: &mut impl MatrixGapRunner,
    base: &str,
    token: &str,
    path: &str,
) -> Result<Value, MatrixHttpError> {
    let response = runner.fetch(
        &MatrixHttpRequest {
            url: format!("{base}/_matrix/client/v3/{path}"),
            timeout: TIMEOUT,
        },
        token,
    )?;
    if (300..400).contains(&response.status) {
        return Err(MatrixHttpError::RedirectRefused);
    }
    if !(200..300).contains(&response.status) {
        return Err(MatrixHttpError::HttpStatus(response.status));
    }
    if response.body.len() > MAX_BODY {
        return Err(MatrixHttpError::InvalidPage);
    }
    let decoded: Value =
        serde_json::from_slice(&response.body).map_err(|_| MatrixHttpError::InvalidJson)?;
    if !decoded.is_object() {
        return Err(MatrixHttpError::InvalidJson);
    }
    Ok(decoded)
}

fn copy_keys(source: &Value, keys: &[&str]) -> Map<String, Value> {
    keys.iter()
        .filter_map(|key| {
            source
                .get(*key)
                .map(|value| ((*key).to_owned(), value.clone()))
        })
        .collect()
}

// Keep only the original transaction candidate facts already consumed by
// the host's exact receipt predicate, not unrelated timeline content.
fn candidate(row: &Value, transaction: &str) -> Option<Value> {
    let unsigned = row.get("unsigned")?.as_object()?;
    if unsigned.get("transaction_id")?.as_str()? != transaction {
        return None;
    }
    let mut event = copy_keys(row, &["type", "sender", "room_id", "event_id"]);
    event.insert("unsigned".into(), json!({"transaction_id":transaction}));
    let mut content = copy_keys(&row["content"], &["msgtype", "body"]);
    if row["content"].get("m.relates_to").is_some() {
        content.insert("m.relates_to".into(), Value::Null);
    }
    event.insert("content".into(), Value::Object(content));
    Some(Value::Object(event))
}

fn read_with(
    base: &str,
    token: &str,
    room: &str,
    transaction: &str,
    pages: usize,
    runner: &mut impl MatrixGapRunner,
) -> Result<Value, MatrixHttpError> {
    let origin = Url::parse(base).map_err(|_| MatrixHttpError::InvalidConfig)?;
    let secure = origin.scheme() == "https"
        || (origin.scheme() == "http"
            && matches!(origin.host_str(), Some("localhost" | "127.0.0.1"))
            && (base.starts_with("http://localhost:") || base.starts_with("http://127.0.0.1:")));
    if !secure
        || !crate::http_endpoint_shape::valid_read_endpoint(&origin)
        || token.is_empty()
        || token.bytes().any(|b| matches!(b, b'\r' | b'\n'))
        || room.is_empty()
        || room.len() > 1024
        || transaction.is_empty()
        || transaction.len() > 1024
        || !(1..=3).contains(&pages)
    {
        return Err(MatrixHttpError::InvalidConfig);
    }
    let base = base.trim_end_matches('/');
    let who = fetch(runner, base, token, "account/whoami")?;
    let sender = who["user_id"]
        .as_str()
        .filter(|id| id.starts_with('@'))
        .ok_or(MatrixHttpError::InvalidPage)?;
    let filter = encode(r#"{"room": {"timeline": {"limit": 1}}}"#, false);
    let sync = fetch(
        runner,
        base,
        token,
        &format!("sync?timeout=0&filter={filter}"),
    )?;
    let mut cursor = sync["next_batch"]
        .as_str()
        .filter(|id| !id.is_empty())
        .map(str::to_owned);
    let encoded_room = encode(room, false);
    let mut events = Vec::new();
    for _ in 0..pages {
        let Some(start) = cursor else {
            break;
        };
        if start.len() > 16 * 1024 {
            return Err(MatrixHttpError::InvalidPage);
        }
        let path = format!(
            "rooms/{encoded_room}/messages?from={}&dir=b&limit={LIMIT}",
            encode(&start, false)
        );
        let page = fetch(runner, base, token, &path)?;
        let chunk = page["chunk"]
            .as_array()
            .ok_or(MatrixHttpError::InvalidPage)?;
        if chunk.len() > LIMIT {
            return Err(MatrixHttpError::InvalidPage);
        }
        events.extend(chunk.iter().filter_map(|row| candidate(row, transaction)));
        if chunk.len() < LIMIT {
            break;
        }
        cursor = page["end"]
            .as_str()
            .filter(|id| !id.is_empty())
            .map(str::to_owned);
    }
    Ok(json!({"sender":sender,"room_id":room,"transaction_id":transaction,"events":events}))
}

/// Config and room come from the existing verified connector vault boundary.
/// Only the fixed original readback effect is exposed, not generic HTTP.
pub fn read_original_timeline(
    base: &str,
    token: &str,
    room: &str,
    transaction: &str,
    pages: usize,
) -> Result<Value, MatrixHttpError> {
    read_with(base, token, room, transaction, pages, &mut OriginalRunner)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;
    struct Fake {
        values: VecDeque<MatrixHttpResponse>,
        paths: Vec<String>,
    }
    impl MatrixGapRunner for Fake {
        fn fetch(
            &mut self,
            req: &MatrixHttpRequest,
            token: &str,
        ) -> Result<MatrixHttpResponse, MatrixHttpError> {
            assert_eq!(token, "synthetic");
            assert_eq!(req.timeout, TIMEOUT);
            self.paths.push(req.url.clone());
            self.values.pop_front().ok_or(MatrixHttpError::Transport)
        }
    }
    fn response(value: Value) -> MatrixHttpResponse {
        MatrixHttpResponse {
            status: 200,
            body: serde_json::to_vec(&value).unwrap(),
        }
    }
    #[test]
    fn exact_get_sequence_original_candidates_and_refusals() {
        let row = json!({"type":"m.room.message","sender":"@fixture:host","event_id":"$fixture",
            "content":{"msgtype":"m.text","body":"fictional","opaque":"unrelated"},
            "unsigned":{"transaction_id":"txn","opaque":"unrelated"}});
        let mut rows =
            vec![json!({"unsigned":{"transaction_id":"other"},"content":{"body":"foreign"}}); 100];
        rows[1] = row.clone();
        let mut fake = Fake {
            values: VecDeque::from([
                response(json!({"user_id":"@fixture:host"})),
                response(json!({"next_batch":"start+/"})),
                response(json!({"chunk":rows,"end":"next"})),
                response(json!({"chunk":[row]})),
            ]),
            paths: vec![],
        };
        let value = read_with(
            "https://fixture.invalid/matrix",
            "synthetic",
            "!room:host",
            "txn",
            3,
            &mut fake,
        )
        .unwrap();
        assert_eq!(value["events"].as_array().unwrap().len(), 2);
        let wire = value.to_string();
        assert!(
            !wire.contains("opaque") && !wire.contains("foreign") && !wire.contains("synthetic")
        );
        assert_eq!(fake.paths.iter().map(String::as_str).collect::<Vec<_>>(),vec![
            "https://fixture.invalid/matrix/_matrix/client/v3/account/whoami",
            "https://fixture.invalid/matrix/_matrix/client/v3/sync?timeout=0&filter=%7B%22room%22%3A%20%7B%22timeline%22%3A%20%7B%22limit%22%3A%201%7D%7D%7D",
            "https://fixture.invalid/matrix/_matrix/client/v3/rooms/%21room%3Ahost/messages?from=start%2B%2F&dir=b&limit=100",
            "https://fixture.invalid/matrix/_matrix/client/v3/rooms/%21room%3Ahost/messages?from=next&dir=b&limit=100"
        ]);
        let mut refuse = Fake {
            values: VecDeque::new(),
            paths: vec![],
        };
        for base in [
            "http://fixture.invalid",
            "https://user:pass@fixture.invalid",
            "https://fixture.invalid/?x=y",
        ] {
            assert!(read_with(base, "synthetic", "!room:host", "txn", 3, &mut refuse).is_err());
        }
        assert!(refuse.paths.is_empty());
        refuse.values.push_back(MatrixHttpResponse {
            status: 302,
            body: vec![],
        });
        assert_eq!(
            read_with(
                "https://fixture.invalid",
                "synthetic",
                "!room:host",
                "txn",
                3,
                &mut refuse
            ),
            Err(MatrixHttpError::RedirectRefused)
        );
        assert_eq!(refuse.paths.len(), 1);
        let mut oversized = Fake {
            values: VecDeque::from([
                response(json!({"user_id":"@fixture:host"})),
                response(json!({"next_batch":"x".repeat(16*1024+1)})),
            ]),
            paths: vec![],
        };
        assert_eq!(
            read_with(
                "https://fixture.invalid",
                "synthetic",
                "!room:host",
                "txn",
                3,
                &mut oversized
            ),
            Err(MatrixHttpError::InvalidPage)
        );
        assert_eq!(oversized.paths.len(), 2);
    }
}
