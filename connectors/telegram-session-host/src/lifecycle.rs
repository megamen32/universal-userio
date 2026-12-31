use anyhow::{Context, Result, ensure};
use reqwest::blocking::Client;
use serde_json::{Value as V, json};

pub(super) struct StartedAccount {
    pub account_ref: String,
    pub grant: V,
}

pub(super) fn start(client: &Client, host: &str, token: &str, account_id: &str) -> Result<StartedAccount> {
    let grant: V = client.post(format!("{host}/grants"))
        .bearer_auth(token)
        .json(&json!({"account_id": account_id, "cloud_protocol_major": 1, "schema_version": 1, "grant_request_key": format!("session-host:{account_id}")}))
        .send().context("grant request")?.error_for_status()?.json()?;
    let handle = grant["account_handle"].as_str().context("account handle")?;
    let operation: V = client.post(format!("{host}/operations"))
        .bearer_auth(token)
        .json(&json!({"account": handle, "method": "get_me", "arguments": {}}))
        .send().context("get_me request")?.error_for_status()?.json()?;
    let user_id = operation["result"]["id"].as_i64().context("get_me user id")?;
    ensure!(user_id > 0);
    Ok(StartedAccount { account_ref: format!("telegram:{user_id}"), grant })
}

pub(super) fn stop(client: &Client, host: &str, token: &str, grant: &V) -> Result<()> {
    let handle = grant["account_handle"].as_str().context("account handle")?;
    client.delete(format!("{host}/grants/{handle}")).bearer_auth(token).send()?.error_for_status()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{io::{Read, Write}, net::TcpListener, sync::{Arc, Mutex}, thread};

    fn fake() -> (String, Arc<Mutex<Vec<String>>>, thread::JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let copy = seen.clone();
        let handle = thread::spawn(move || {
            for _ in 0..3 {
                let (mut stream, _) = listener.accept().unwrap();
                let mut buf = [0; 4096]; let size = stream.read(&mut buf).unwrap();
                let request = String::from_utf8_lossy(&buf[..size]);
                copy.lock().unwrap().push(request.lines().next().unwrap().to_owned());
                let body = if request.starts_with("POST /grants") { r#"{"account_handle":"g"}"# }
                    else if request.starts_with("POST /operations") { r#"{"result":{"id":42}}"# } else { "{}" };
                write!(stream, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{}", body.len(), body).unwrap();
            }
        });
        (format!("http://{address}"), seen, handle)
    }

    #[test]
    fn live_account_gets_ref_and_reads() {
        let (host, seen, server) = fake();
        let started = start(&Client::new(), &host, "token", "broker-id").unwrap();
        assert_eq!(started.account_ref, "telegram:42");
        assert_eq!(seen.lock().unwrap().len(), 2);
        stop(&Client::new(), &host, "token", &started.grant).unwrap();
        server.join().unwrap();
    }

    #[test]
    fn failing_get_me_never_produces_ref_and_is_retryable() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let host = format!("http://{}", listener.local_addr().unwrap());
        thread::spawn(move || { let (mut s, _) = listener.accept().unwrap(); let mut b=[0;2048]; let _=s.read(&mut b); let body=r#"{"error":"offline"}"#; write!(s,"HTTP/1.1 500 Error\r\nContent-Length: {}\r\n\r\n{}",body.len(),body).unwrap(); });
        assert!(start(&Client::new(), &host, "token", "broker-id").is_err());
    }

    #[test]
    fn stopped_account_releases_its_grant() {
        let (host, seen, server) = fake();
        let started = start(&Client::new(), &host, "token", "broker-id").unwrap();
        stop(&Client::new(), &host, "token", &started.grant).unwrap();
        server.join().unwrap();
        assert!(seen.lock().unwrap().iter().any(|line| line.starts_with("DELETE /grants/g")));
    }
}
