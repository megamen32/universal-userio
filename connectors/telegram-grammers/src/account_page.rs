use crate::store::Config;
use rusqlite::{Connection, OpenFlags};
use std::io::{Read, Write};
use std::net::{Ipv4Addr, TcpStream};
use std::time::Duration;
use tiny_http::{Header, Request, Response};

pub(crate) fn check_browser(request: &Request, user: &str) -> Result<(), u16> {
    let mut sessions = request.headers().iter().filter(|h| h.field.equiv("Cookie"))
        .flat_map(|h| h.value.as_str().split(';'))
        .filter_map(|part| part.trim().strip_prefix("userio_web_session="));
    let session = sessions.next().filter(|s| !s.is_empty() && s.len() <= 4096 && s.bytes().all(|b| b.is_ascii_graphic())).ok_or(401u16)?;
    if sessions.next().is_some() { return Err(401); }
    let port = match std::env::var("USERIO_CONNECTOR_BACKEND_PORT") {
        Ok(value) => value.parse::<u16>().map_err(|_| 503u16)?,
        Err(std::env::VarError::NotPresent) => 18093,
        Err(_) => return Err(503),
    };
    let timeout = Duration::from_secs(2);
    let mut stream = TcpStream::connect_timeout(&(Ipv4Addr::LOCALHOST, port).into(), timeout).map_err(|_| 503u16)?;
    stream.set_read_timeout(Some(timeout)).map_err(|_| 503u16)?;
    stream.set_write_timeout(Some(timeout)).map_err(|_| 503u16)?;
    write!(stream, "GET /v1/connection-principal HTTP/1.1\r\nHost: localhost\r\nCookie: userio_web_session={session}\r\nConnection: close\r\n\r\n").map_err(|_| 503u16)?;
    let mut response = String::new();
    stream.take(8192).read_to_string(&mut response).map_err(|_| 503u16)?;
    if response.len() >= 8192 { return Err(503); }
    let (headers, body) = response.split_once("\r\n\r\n").ok_or(503u16)?;
    if !headers.starts_with("HTTP/1.0 200 ") && !headers.starts_with("HTTP/1.1 200 ") { return Err(403); }
    let principal: serde_json::Value = serde_json::from_str(body).map_err(|_| 503u16)?;
    if principal["can_manage"] != true || principal["user_id"] != user { return Err(403); }
    Ok(())
}

fn page(request: &Request, config: &Config, connected: bool) -> Result<String, u16> {
    check_browser(request, &config.user)?;
    let db = Connection::open_with_flags(&config.db, OpenFlags::SQLITE_OPEN_READ_ONLY).map_err(|_| 503u16)?;
    let name: String = db.query_row(
        "SELECT display_name FROM provider_accounts WHERE user_id=?1 AND id=?2 AND provider='telegram' AND enabled=1",
        [&config.user, &config.account], |row| row.get(0),
    ).map_err(|e| if matches!(e, rusqlite::Error::QueryReturnedNoRows) { 404u16 } else { 503 })?;
    let name = name.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
    let state = if connected { "Подключён" } else { "Не подключён" };
    Ok(format!("<!doctype html><html lang=ru><meta charset=utf-8><meta name=viewport content='width=device-width, initial-scale=1'><title>Telegram — UserIO</title><main><h1>Telegram</h1><h2>{name}</h2><p>{state}</p><a href='/'>Вернуться в UserIO</a></main></html>"))
}

    pub(crate) fn show(request: Request, config: &Config, connected: bool) {
    let (status, body) = match page(&request, config, connected) {
        Ok(html) => (200, html),
        Err(status) => (status, "Страница недоступна".into()),
    };
    let response = Response::from_string(body).with_status_code(status)
        .with_header(Header::from_bytes("Content-Type", "text/html; charset=utf-8").unwrap())
        .with_header(Header::from_bytes("Content-Security-Policy", "default-src 'none'; frame-ancestors 'none'").unwrap())
        .with_header(Header::from_bytes("Cache-Control", "no-store").unwrap());
    let _ = request.respond(response);
}
