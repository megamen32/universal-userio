use anyhow::{bail, Context, Result};
use reqwest::blocking::Client;
use serde_json::Value as V;

use crate::settings::BrokerSettings;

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
    let page: V = response.json().context("broker accounts response")?;
    // The broker answers a bare array; a page under `accounts` is taken too.
    let rows = page
        .as_array()
        .or_else(|| page["accounts"].as_array())
        .context("broker accounts response")?;
    rows.iter()
        .map(|row| {
            row["id"]
                .as_str()
                .filter(|id| !id.is_empty())
                .map(str::to_owned)
                .context("account id")
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{io::{Read, Write}, net::TcpListener, thread};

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
            assert!(request.to_ascii_lowercase().contains("authorization: bearer token"));
            assert!(request.contains("platform=telegram&status=active&consumer=autogram"));
            write!(stream, "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}", body.len()).unwrap();
        });
        (BrokerSettings { url: format!("http://{address}"), consumer: "autogram".into(), token: "token".into() }, handle)
    }

    #[test]
    fn two_ids_are_listed() {
        let (settings, server) = broker_response("200 OK", r#"{"accounts":[{"id":"one"},{"id":"two"}]}"#);
        assert_eq!(read(&Client::new(), &settings).unwrap(), ["one", "two"]);
        server.join().unwrap();
    }

    #[test]
    fn unauthorized_response_is_an_error() {
        let (settings, server) = broker_response("401 Unauthorized", r#"{"detail":"invalid token"}"#);
        assert!(read(&Client::new(), &settings).is_err());
        server.join().unwrap();
    }

    #[test]
    fn empty_page_is_an_empty_list() {
        let (settings, server) = broker_response("200 OK", r#"{"accounts":[]}"#);
        assert!(read(&Client::new(), &settings).unwrap().is_empty());
        server.join().unwrap();
    }

    #[test]
    fn the_brokers_bare_array_is_listed_too() {
        let (settings, server) = broker_response("200 OK", r#"[{"id":"one"},{"id":"two"}]"#);
        assert_eq!(read(&Client::new(), &settings).unwrap(), ["one", "two"]);
        server.join().unwrap();
    }
}
