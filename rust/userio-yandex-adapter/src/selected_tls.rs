//! Fixed legacy local Xiva endpoint. TLS and credentials must be provided
//! by the retained selected owner/vault source, never ambient defaults.
use super::{read_history_checked, valid_request_id, ReadError, MAX_BYTES};
use rustls::ClientConfig;
use serde_json::Value;
use std::{
    net::{TcpStream, ToSocketAddrs},
    sync::Arc,
    time::{Duration, Instant},
};
use tungstenite::{
    client::IntoClientRequest, client_tls_with_config, handshake::client::Request,
    http::HeaderValue, protocol::WebSocketConfig, stream::MaybeTlsStream, Connector,
};

const HOST: &str = "push.yandex.ru";
const ORIGIN: &str = "https://telemost.yandex.ru";

/// Legacy cookie dictionary produced a single Cookie header. Refuse header
/// splitting, duplicate names, or unsupported cookie-octets before TLS I/O.
pub fn validate_cookie_header(cookie: &str) -> bool {
    let mut names = std::collections::BTreeSet::new();
    !cookie.is_empty()
        && cookie.len() <= 32_000
        && cookie.split("; ").all(|entry| {
            let Some((name, value)) = entry.split_once('=') else {
                return false;
            };
            !name.is_empty()
                && names.insert(name)
                && name.bytes().all(|b| {
                    b.is_ascii_alphanumeric()
                        || matches!(
                            b,
                            b'!' | b'#'
                                | b'$'
                                | b'%'
                                | b'&'
                                | b'\''
                                | b'*'
                                | b'+'
                                | b'-'
                                | b'.'
                                | b'^'
                                | b'_'
                                | b'`'
                                | b'|'
                                | b'~'
                        )
                })
                && value
                    .bytes()
                    .all(|b| matches!(b,0x21|0x23..=0x2b|0x2d..=0x3a|0x3c..=0x5b|0x5d..=0x7e))
        })
}
fn request(uid: &str, session: &str, cookie: &str) -> Result<Request, ReadError> {
    if uid.is_empty()
        || !uid.bytes().all(|v| v.is_ascii_digit())
        || !valid_request_id(session)
        || !validate_cookie_header(cookie)
    {
        return Err(ReadError::Scope);
    }
    let url=format!("wss://{HOST}/v2/subscribe/websocket?service=messenger-prod%3Aversion5%2Acommon%2Bversion5%2Amain&session={session}&client=web_main&user={uid}");
    let mut request = url.into_client_request().map_err(|_| ReadError::Scope)?;
    let mut header = HeaderValue::from_str(cookie).map_err(|_| ReadError::Scope)?;
    header.set_sensitive(true);
    request.headers_mut().insert("Cookie", header);
    request
        .headers_mut()
        .insert("Origin", HeaderValue::from_static(ORIGIN));
    Ok(request)
}

/// Real TLS WebSocket with exact fixed SNI/URI, bounded legacy local
/// connect/receive. Explicit selected TLS roots only. Single handshake:
/// unlike general connect(), never follow a redirect with a Cookie.
pub fn open_selected_history(
    tls: Arc<ClientConfig>,
    uid: &str,
    guid: &str,
    cookie: &str,
    session: &str,
    request_ids: [&str; 2],
    chat_id: &str,
    before: u64,
    limit: u8,
    verify: &mut impl FnMut() -> Result<(), ReadError>,
) -> Result<Value, ReadError> {
    let request = request(uid, session, cookie)?;
    if session == request_ids[0]
        || session == request_ids[1]
        || request_ids[0] == request_ids[1]
        || !request_ids.iter().all(|v| valid_request_id(v))
        || guid.is_empty()
        || guid.len() > 200
        || guid.chars().any(char::is_control)
        || chat_id.chars().count() > 200
        || chat_id.chars().any(char::is_control)
        || !(1..=50).contains(&limit)
    {
        return Err(ReadError::Scope);
    }
    verify()?;
    let addresses = (HOST, 443)
        .to_socket_addrs()
        .map_err(|_| ReadError::Transport)?;
    let end = Instant::now() + Duration::from_secs(5);
    let mut connection = None;
    for address in addresses {
        verify()?;
        let Some(remaining) = end.checked_duration_since(Instant::now()) else {
            break;
        };
        if remaining.is_zero() {
            break;
        }
        if let Ok(stream) = TcpStream::connect_timeout(&address, remaining) {
            connection = Some(stream);
            break;
        }
    }
    let stream = connection.ok_or(ReadError::Transport)?;
    stream
        .set_read_timeout(Some(Duration::from_secs(8)))
        .map_err(|_| ReadError::Transport)?;
    stream
        .set_write_timeout(Some(Duration::from_secs(8)))
        .map_err(|_| ReadError::Transport)?;
    verify()?;
    let config = WebSocketConfig::default()
        .write_buffer_size(0)
        .max_write_buffer_size(MAX_BYTES * 2)
        .max_message_size(Some(MAX_BYTES))
        .max_frame_size(Some(MAX_BYTES));
    let (mut socket, _) =
        client_tls_with_config(request, stream, Some(config), Some(Connector::Rustls(tls)))
            .map_err(|_| ReadError::Transport)?;
    if !matches!(socket.get_ref(), MaybeTlsStream::Rustls(_)) {
        return Err(ReadError::Transport);
    }
    verify()?;
    let value = read_history_checked(
        &mut socket,
        uid,
        guid,
        request_ids,
        chat_id,
        before,
        limit,
        verify,
    )?;
    verify()?;
    Ok(value)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_synthetic_xiva_uri_and_sensitive_cookie() {
        let req = request(
            "123",
            "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
            "a=fiction; b=x=y",
        )
        .unwrap();
        assert_eq!(req.uri().to_string(),"wss://push.yandex.ru/v2/subscribe/websocket?service=messenger-prod%3Aversion5%2Acommon%2Bversion5%2Amain&session=aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa&client=web_main&user=123");
        assert_eq!(req.headers()["origin"], ORIGIN);
        assert!(req.headers()["cookie"].is_sensitive());
        assert_eq!(req.headers()["cookie"], "a=fiction; b=x=y");
        for bad in [
            "a=x\r\nX-Header: y",
            "a=x; a=y",
            "a=x;other=y",
            "a=x y",
            "a=x; b=foo;bad",
        ] {
            assert!(request("123", "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa", bad).is_err());
        }
        assert!(request("1&user=9", "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa", "a=fiction").is_err());
    }
}
