//! Lightweight outside HTTP fixture of the actual shared native frontend route
//! gate and embedded public renderer. No database or credentials are opened.
#[path = "../src/native_frontend_routes.rs"]
mod frontend_routes;

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::time::Duration;

// Fixture supplies the already-verified boolean separately from HTTP input;
// the production credential verification is exercised by the staged raw fixture.
fn http_with_fixture_principal(method: &str, target: &str, verified: bool) -> (u16, Option<String>, Vec<u8>) {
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
        let (status, location, body) = if frontend_routes::selected(method, target) {
            if let Some(page) = frontend_routes::public_page(path) {
                ("200 OK", None, page.to_vec())
            } else if frontend_routes::requires_principal(path) {
                if verified {
                    ("200 OK", None, frontend_routes::verified_page(path).unwrap())
                } else if let Some(location) = frontend_routes::unverified_redirect(path, target) {
                    ("302 Found", Some(location), Vec::new())
                } else {
                    ("200 OK", None,frontend_routes::LANDING.to_vec())
                }
            } else {
                ("404 Not Found", None,b"not found".to_vec())
            }
        } else if method == "GET" {
            ("404 Not Found", None,b"not found".to_vec())
        } else {
            ("405 Method Not Allowed", None,b"method not allowed".to_vec())
        };
        let location_header=location.map_or(String::new(), |v| format!("Location: {v}\r\n"));
        let header = format!("HTTP/1.1 {status}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\n{location_header}Connection: close\r\n\r\n", body.len());
        stream.write_all(header.as_bytes()).unwrap();
        stream.write_all(&body).unwrap();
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
    let location=header.lines().find_map(|line|line.strip_prefix("Location: ")).map(str::to_owned);
    (status,location,response[boundary..].to_vec())
}
fn http(method:&str,target:&str) -> (u16,Vec<u8>) {
    let (status,_,body)=http_with_fixture_principal(method,target,false);
    (status,body)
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
    let phone=include_bytes!("../../../src/universal_userio/static/connect-phone.html");
    for path in ["/connect-phone","/connect-phone?fixture=1"] {
        let (status,body) = http("GET",path);
        assert_eq!(status,200,"{path}");
        assert_eq!(body.as_slice(),phone,"{path}");
    }
}

#[test]
fn help_navigation_refuses_unlisted_paths_and_non_get() {
    for path in ["/docs/other","/docs.html","/docs//","/connect-mcp/","/docs/%2e%2e/connect-mcp","/docs/../connect-mcp","/Docs","/connect-phone/","/connect-phone.html","/connect-phone/../docs","/sms-gateway/agent/download"] {
        assert_eq!(http("GET",path).0,404,"{path}");
    }
    for method in ["POST","DELETE","PUT","HEAD"] {
        for path in ["/docs","/docs/","/docs/index.html","/connect-mcp","/connect-phone"] {
            assert_eq!(http(method,path).0,405,"{method} {path}");
        }
    }
}

#[test]
fn legacy_authenticated_account_shell_routes_require_existing_principal_and_match_bytes() {
    let index=include_bytes!("../../../src/universal_userio/static/index.html");
    assert_eq!(http_with_fixture_principal("GET","/",true),(200,None,index.to_vec()));
    assert_eq!(http_with_fixture_principal("GET","/app?view=fixture",false),
        (302,Some("/login?next=%2Fapp%3Fview%3Dfixture".into()),Vec::new()));
    let expected=include_bytes!("../../../src/universal_userio/static/connect-accounts.html");
    for path in ["/accounts","/accounts/connect/new","/vk/connect/new","/matrix/connect/new",
        "/mail/connect/new","/vk/community/connect/new","/vk/personal/connect/new",
        "/gmail/connect/new","/accounts/connect/new?fixture=1"] {
        let (status,location,body)=http_with_fixture_principal("GET",path,false);
        assert_eq!((status,location,body),(302,Some("/login".into()),Vec::new()),"{path}");
        let (status,location,body)=http_with_fixture_principal("GET",path,true);
        assert_eq!(status,200,"{path}");
        assert!(location.is_none());
        assert_eq!(body.as_slice(),expected,"{path}");
    }
    for path in ["/accounts/","/accounts/connect","/accounts/connect/other","/vk/callback",
        "/vk/community/connect/new/","/gmail/connect/new/","/connect-accounts.html","/accounts/%2e%2e"] {
        for verified in [false,true] {
            assert_eq!(http_with_fixture_principal("GET",path,verified).0,404,"{path}");
        }
    }
    for method in ["POST","DELETE","PUT","HEAD"] {
        assert_eq!(http_with_fixture_principal(method,"/accounts",true).0,405,"{method}");
    }
}
