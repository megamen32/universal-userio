use super::*;
use std::io::{Cursor, Read, Write};

struct Fixture {
    incoming: Cursor<Vec<u8>>,
    written: Vec<u8>,
}
impl Fixture {
    fn new(incoming: Vec<u8>) -> Self {
        Self {
            incoming: Cursor::new(incoming),
            written: vec![],
        }
    }
}
impl Read for Fixture {
    fn read(&mut self, data: &mut [u8]) -> std::io::Result<usize> {
        self.incoming.read(data)
    }
}
impl Write for Fixture {
    fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
        self.written.extend_from_slice(data);
        Ok(data.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

#[test]
fn handshake_uses_only_existing_max_web_endpoint_and_origin() {
    let request = fixed_request().unwrap();
    assert_eq!(request.uri().to_string(), "wss://api.oneme.ru/websocket");
    assert_eq!(
        request.headers().get("Origin").unwrap(),
        "https://web.max.ru"
    );
    assert_eq!(request.headers().get("Host").unwrap(), "api.oneme.ru");
}

#[test]
fn socks_noauth_negotiates_fixed_remote_domain_without_direct_fallback() {
    let mut socket = Fixture::new(vec![5, 0, 5, 0, 0, 1, 127, 0, 0, 1, 1, 187]);
    socks5_connect(&mut socket).unwrap();
    let mut expected = vec![5, 1, 0, 5, 1, 0, 3, 12];
    expected.extend_from_slice(b"api.oneme.ru");
    expected.extend_from_slice(&443u16.to_be_bytes());
    assert_eq!(socket.written, expected);
    let mut auth_refused = Fixture::new(vec![5, 2]);
    assert!(socks5_connect(&mut auth_refused).is_err());
    assert_eq!(auth_refused.written, vec![5, 1, 0]);
    let mut connect_refused = Fixture::new(vec![5, 0, 5, 5, 0, 1]);
    assert!(socks5_connect(&mut connect_refused).is_err());
    assert_eq!(connect_refused.written, expected);
}
