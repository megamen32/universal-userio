//! Lightweight outside HTTP fixture of the actual shared native frontend route
//! gate and embedded public renderer. No database or credentials are opened.
#[path = "../src/native_frontend_routes.rs"]
mod frontend_routes;

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::time::Duration;

fn http(method: &str, target: &str) -> (u16, Vec<u8>) {
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let address = listener.local_addr().unwrap();
    let worker = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        stream.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
        stream.set_write_timeout(Some(Duration::from_secs(3))).unwrap();
        let mut reader = BufReader::new(&stream);
        let mut line = String::new();
        reader.read_line(&mut line).unwrap();
        let mut fields = line.split_whitespace();
        let method = fields.next().unwrap();
        let target = fields.next().unwrap();
        let path = target.split('?').next().unwrap();
        loop {
            let mut field = String::new();
            if reader.read_line(&mut field).unwrap() == 0 || field == "\r\n" {break;}
        }
        drop(reader);
        let page = frontend_routes::selected(method, target)
            .then(|| frontend_routes::public_page(path))
            .flatten();
        let (status, body) = match page {
            Some(bytes) => ("200 OK", bytes),
            None if method == "GET" => ("404 Not Found", b"not found".as_slice()),
            None => ("405 Method Not Allowed", b"method not allowed".as_slice()),
        };
        let header = format!("HTTP/1.1 {status}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
        stream.write_all(header.as_bytes()).unwrap();
        stream.write_all(body).unwrap();
    });
    let mut client = TcpStream::connect_timeout(&address, Duration::from_secs(3)).unwrap();
    client.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
    client.write_all(format!("{method} {target} HTTP/1.1\r\nHost: {address}\r\nConnection: close\r\n\r\n").as_bytes()).unwrap();
    let mut response = Vec::new();
    client.read_to_end(&mut response).unwrap();
    worker.join().unwrap();
    let boundary = response.windows(4).position(|v| v == b"\r\n\r\n").unwrap() + 4;
    let header = std::str::from_utf8(&response[..boundary]).unwrap();
    let status = header.split_whitespace().nth(1).unwrap().parse().unwrap();
    (status, response[boundary..].to_vec())
}

#[test]
fn legacy_public_help_navigation_matches_exact_embedded_html_without_credentials() {
    let docs = include_bytes!("../../../src/universal_userio/static/docs.html");
    let guide = include_bytes!("../../../src/universal_userio/static/connect-mcp.html");
    // Existing public landing is a positive control.
    let landing = include_bytes!("../../../src/universal_userio/static/landing.html");
    assert_eq!(http("GET","/welcome"), (200,landing.to_vec()));
    for path in ["/docs","/docs/","/docs/index.html","/docs?view=short"] {
        let (status,body) = http("GET",path);
        assert_eq!(status,200,"{path}");
        assert_eq!(body.as_slice(),docs,"{path}");
    }
    for path in ["/connect-mcp","/connect-mcp?source=fictional"] {
        let (status,body) = http("GET",path);
        assert_eq!(status,200,"{path}");
        assert_eq!(body.as_slice(),guide,"{path}");
    }
}

#[test]
fn help_navigation_refuses_unlisted_paths_and_non_get() {
    for path in ["/docs/other","/docs.html","/docs//","/connect-mcp/","/docs/%2e%2e/connect-mcp","/docs/../connect-mcp","/Docs","/connect-phone"] {
        assert_eq!(http("GET",path).0,404,"{path}");
    }
    for method in ["POST","DELETE","PUT","HEAD"] {
        for path in ["/docs","/docs/","/docs/index.html","/connect-mcp"] {
            assert_eq!(http(method,path).0,405,"{method} {path}");
        }
    }
}
