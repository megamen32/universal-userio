//! Fixed existing admitted Matrix plaintext text send: one encryption check
//! and one stable transaction PUT. No caller path, recipient selection, generic
//! request, retries or authorization. Existing registered connector owns the
//! account/room/send grant and derives the same immutable draft transaction.
use crate::matrix_gap::encode;
use serde_json::{json, Value};
use std::{io::Read, time::Duration};

const MAX_RECEIPT_BYTES: usize = 65_536;
const TIMEOUT: Duration = Duration::from_secs(15);

#[derive(Debug, PartialEq, Eq)]
enum Outcome {
    Sent(String),
    NotSubmitted,
    Unknown,
}

struct FixedRequest {
    method: &'static str,
    url: String,
    body: Option<String>,
}

struct Response {
    status: u16,
    body: Vec<u8>,
}

trait Runner {
    fn request(&mut self, req: FixedRequest, token: &str) -> Result<Response, ()>;
}

struct HttpRunner;
impl Runner for HttpRunner {
    fn request(&mut self, req: FixedRequest, token: &str) -> Result<Response, ()> {
        // Fresh connection; never forward a bearer on redirect or invoke a
        // second PUT after an uncertain result.
        let agent = ureq::AgentBuilder::new()
            .timeout(TIMEOUT)
            .redirects(0)
            .build();
        let request = agent
            .request(req.method, &req.url)
            .set("Authorization", &format!("Bearer {token}"))
            .set("Content-Type", "application/json");
        let response = match req.body.as_deref() {
            Some(body) => request.send_string(body),
            None => request.call(),
        };
        let response = match response {
            Ok(response) => response,
            Err(ureq::Error::Status(status, _)) => {
                return Ok(Response {
                    status,
                    body: vec![],
                })
            }
            Err(ureq::Error::Transport(_)) => return Err(()),
        };
        let status = response.status();
        let mut body = Vec::new();
        if req.method == "PUT" && (200..300).contains(&status) {
            response
                .into_reader()
                .take(MAX_RECEIPT_BYTES as u64 + 1)
                .read_to_end(&mut body)
                .map_err(|_| ())?;
            if body.len() > MAX_RECEIPT_BYTES {
                return Err(());
            }
        }
        Ok(Response { status, body })
    }
}

fn valid_transaction(txn: &str) -> bool {
    txn.strip_prefix("userio-").is_some_and(|id| {
        id.len() == 32
            && id
                .bytes()
                .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
    })
}

fn send_with(
    base: &str,
    token: &str,
    room: &str,
    txn: &str,
    body: &str,
    runner: &mut impl Runner,
) -> Outcome {
    let Ok(origin) = url::Url::parse(base) else {
        return Outcome::Unknown;
    };
    if !crate::http_endpoint_shape::valid_read_endpoint(&origin)
        || token.is_empty()
        || token.bytes().any(|b| matches!(b, b'\r' | b'\n'))
        || room.is_empty()
        || !valid_transaction(txn)
        || body.is_empty()
    {
        return Outcome::Unknown;
    }
    let base = base.trim_end_matches('/');
    let encoded_room = encode(room, false);
    let room_base = format!("{base}/_matrix/client/v3/rooms/{encoded_room}");
    let status = match runner.request(
        FixedRequest {
            method: "GET",
            url: format!("{room_base}/state/m.room.encryption"),
            body: None,
        },
        token,
    ) {
        Ok(response) => response.status,
        Err(()) => return Outcome::Unknown,
    };
    // Only the existing exact 404 preflight permits a plaintext PUT. A
    // redirect is uncertain and must never carry credentials or a send.
    match status {
        404 => (),
        301 | 302 | 303 | 307 | 308 => return Outcome::Unknown,
        _ => return Outcome::NotSubmitted,
    }
    let payload = json!({"msgtype":"m.text","body":body}).to_string();
    let response = match runner.request(
        FixedRequest {
            method: "PUT",
            url: format!("{room_base}/send/m.room.message/{txn}"),
            body: Some(payload),
        },
        token,
    ) {
        Ok(response) => response,
        Err(()) => return Outcome::Unknown,
    };
    match response.status {
        401 | 403 | 404 => return Outcome::NotSubmitted,
        status if (200..300).contains(&status) => (),
        _ => return Outcome::Unknown,
    }
    if response.body.len() > MAX_RECEIPT_BYTES {
        return Outcome::Unknown;
    }
    let Ok(value) = serde_json::from_slice::<Value>(&response.body) else {
        return Outcome::Unknown;
    };
    match value["event_id"].as_str().filter(|id| id.starts_with('$')) {
        Some(id) => Outcome::Sent(id.to_owned()),
        None => Outcome::Unknown,
    }
}

/// Private existing configured connector transport receipt, correlated to the
/// exact earlier caller-admitted room and draft transaction. The caller must
/// not infer a delivery or retry from Unknown.
pub fn send_matrix_text(base: &str, token: &str, room: &str, txn: &str, body: &str) -> Value {
    let (status, event_id) = match send_with(base, token, room, txn, body, &mut HttpRunner) {
        Outcome::Sent(id) => ("sent", Some(id)),
        Outcome::NotSubmitted => ("not_submitted", None),
        Outcome::Unknown => ("unknown", None),
    };
    json!({"room_id":room,"transaction_id":txn,"status":status,"event_id":event_id})
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;
    struct Fake {
        responses: VecDeque<Result<Response, ()>>,
        requests: Vec<FixedRequest>,
    }
    impl Runner for Fake {
        fn request(&mut self, req: FixedRequest, token: &str) -> Result<Response, ()> {
            assert_eq!(token, "fictional");
            self.requests.push(req);
            self.responses.pop_front().unwrap()
        }
    }
    fn response(status: u16, body: &str) -> Result<Response, ()> {
        Ok(Response {
            status,
            body: body.as_bytes().to_vec(),
        })
    }
    fn run(responses: Vec<Result<Response, ()>>) -> (Outcome, Vec<FixedRequest>) {
        let mut fake = Fake {
            responses: responses.into(),
            requests: vec![],
        };
        let result = send_with(
            "https://fixture.invalid/matrix/",
            "fictional",
            "!room:host",
            "userio-0123456789abcdef0123456789abcdef",
            "fictional text",
            &mut fake,
        );
        (result, fake.requests)
    }
    #[test]
    fn exact_existing_encryption_preflight_and_stable_put_once() {
        let (got, reqs) = run(vec![
            response(404, ""),
            response(200, r#"{"event_id":"$fixture"}"#),
        ]);
        assert_eq!(got, Outcome::Sent("$fixture".into()));
        assert_eq!(reqs.len(), 2);
        assert_eq!(reqs[0].method, "GET");
        assert_eq!(reqs[0].url,"https://fixture.invalid/matrix/_matrix/client/v3/rooms/%21room%3Ahost/state/m.room.encryption");
        assert!(reqs[0].body.is_none());
        assert_eq!(reqs[1].method, "PUT");
        assert_eq!(reqs[1].url,"https://fixture.invalid/matrix/_matrix/client/v3/rooms/%21room%3Ahost/send/m.room.message/userio-0123456789abcdef0123456789abcdef");
        assert_eq!(
            serde_json::from_str::<Value>(reqs[1].body.as_ref().unwrap()).unwrap(),
            json!({"msgtype":"m.text","body":"fictional text"})
        );
    }
    #[test]
    fn preflight_never_sends_except_exact_404() {
        for (resp, expected) in [
            (response(200, "{}"), Outcome::NotSubmitted),
            (response(403, ""), Outcome::NotSubmitted),
            (response(302, ""), Outcome::Unknown),
            (Err(()), Outcome::Unknown),
        ] {
            let (got, reqs) = run(vec![resp]);
            assert_eq!(got, expected);
            assert_eq!(reqs.len(), 1);
        }
    }
    #[test]
    fn definite_rejection_and_uncertain_send_are_never_replayed() {
        for (resp, expected) in [
            (response(403, ""), Outcome::NotSubmitted),
            (response(503, ""), Outcome::Unknown),
            (response(307, ""), Outcome::Unknown),
            (response(200, r#"{"event_id":"foreign"}"#), Outcome::Unknown),
            (Err(()), Outcome::Unknown),
        ] {
            let (got, reqs) = run(vec![response(404, ""), resp]);
            assert_eq!(got, expected);
            assert_eq!(reqs.len(), 2);
        }
    }
}
