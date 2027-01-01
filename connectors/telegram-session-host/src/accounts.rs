use anyhow::{bail, Context, Result};
use reqwest::blocking::Client;
use serde::Deserialize;

use crate::settings::BrokerSettings;

#[derive(Debug, Deserialize)]
struct Account {
    id: String,
    consumer: Option<String>,
    platform: String,
    status: String,
}

pub(super) fn read(client: &Client, settings: &BrokerSettings) -> Result<Vec<String>> {
    let url = format!(
        "{}/v1/accounts?platform=telegram&status=active&consumer={}",
        settings.url.trim_end_matches('/'),
        urlencoding::encode(&settings.consumer)
    );
    let response = client
        .get(url)
        .bearer_auth(&settings.token)
        .send()
        .context("broker accounts request")?;
    if !response.status().is_success() {
        bail!("broker accounts returned {}", response.status());
    }
    let rows: Vec<Account> = response.json().context("broker accounts response")?;
    Ok(rows
        .into_iter()
        .filter(|row| {
            row.consumer.as_deref() == Some(&settings.consumer)
                && row.platform == "telegram"
                && row.status == "active"
        })
        .map(|row| row.id)
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        io::{Read, Write},
        net::TcpListener,
        thread,
    };

    fn broker_response(status: &str, body: &str) -> (BrokerSettings, thread::JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let body = body.to_owned();
        let status = status.to_owned();
        let handle = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut request = [0; 2048];
            let size = stream.read(&mut request).unwrap();
            let request = String::from_utf8_lossy(&request[..size]);
            assert!(request
                .to_ascii_lowercase()
                .contains("authorization: bearer token"));
            assert!(request.contains("platform=telegram&status=active&consumer=autogram"));
            write!(stream, "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}", body.len()).unwrap();
        });
        (
            BrokerSettings {
                url: format!("http://{address}"),
                consumer: "autogram".into(),
                token: "token".into(),
            },
            handle,
        )
    }

    #[test]
    fn two_ids_are_listed() {
        let (settings, server) = broker_response(
            "200 OK",
            r#"[{"id":"one","consumer":"autogram","platform":"telegram","status":"active"},{"id":"two","consumer":"autogram","platform":"telegram","status":"active"},{"id":"foreign","consumer":"other","platform":"telegram","status":"active"}]"#,
        );
        assert_eq!(read(&Client::new(), &settings).unwrap(), ["one", "two"]);
        server.join().unwrap();
    }

    #[test]
    fn unauthorized_response_is_an_error() {
        let (settings, server) =
            broker_response("401 Unauthorized", r#"{"detail":"invalid token"}"#);
        assert!(read(&Client::new(), &settings).is_err());
        server.join().unwrap();
    }

    #[test]
    fn empty_page_is_an_empty_list() {
        let (settings, server) = broker_response("200 OK", "[]");
        assert!(read(&Client::new(), &settings).unwrap().is_empty());
        server.join().unwrap();
    }
}
