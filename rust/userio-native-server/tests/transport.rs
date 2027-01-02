use serde_json::json;
use std::ffi::OsString;
use userio_native_server::{parse_port, parse_startup_port, route};

#[test]
fn explicit_port_only_and_no_bind_override() {
    assert_eq!(parse_port(&["--port", "0"]), Ok(0));
    assert_eq!(parse_port(&["--port", "65535"]), Ok(65535));
    for args in [
        vec![],
        vec!["--port"],
        vec!["--port", "-1"],
        vec!["--port", "65536"],
        vec!["--port", "+1"],
        vec!["--port", " 80"],
        vec!["--port", "80", "--host", "0.0.0.0"],
    ] {
        assert!(parse_port(&args).is_err());
    }
}

#[test]
fn legacy_loopback_environment_is_consumed_only_on_explicit_selection() {
    fn no_read(_: &str) -> Option<OsString> {
        panic!("ordinary CLI must not read legacy environment")
    }
    assert_eq!(parse_startup_port(&["--port", "0"], no_read), Ok(0));
    assert!(parse_startup_port(&[], no_read).is_err());
    assert!(parse_startup_port(&["--legacy-loopback-env", "--port", "0"], no_read).is_err());
    let args = ["--legacy-loopback-env"];
    let mut keys = Vec::new();
    assert_eq!(
        parse_startup_port(&args, |name| {
            keys.push(name.to_owned());
            None
        }),
        Ok(18093)
    );
    assert_eq!(keys, ["USERIO_HOST", "USERIO_PORT"]);
    for (value, expected) in [("0", 0), ("001", 1), ("18093", 18093), ("65535", 65535)] {
        assert_eq!(
            parse_startup_port(&args, |name| match name {
                "USERIO_HOST" => Some("127.0.0.1".into()),
                "USERIO_PORT" => Some(value.into()),
                _ => panic!("unexpected environment read"),
            }),
            Ok(expected)
        );
    }
}

#[test]
fn legacy_environment_cannot_expand_bind_or_accept_malformed_port() {
    let args = ["--legacy-loopback-env"];
    for invalid_host in [
        "",
        "localhost",
        "::1",
        "0.0.0.0",
        "127.0.0.2",
        " 127.0.0.1",
        "example.invalid",
    ] {
        let rejected = parse_startup_port(&args, |name| match name {
            "USERIO_HOST" => Some(invalid_host.into()),
            _ => panic!("must refuse before reading port when host is invalid"),
        });
        assert!(rejected.is_err(), "host {invalid_host:?}");
    }
    for invalid_port in ["", "-1", "+1", " 80", "80 ", "65536", "1.5", "٠١"] {
        let rejected = parse_startup_port(&args, |name| match name {
            "USERIO_HOST" => None,
            "USERIO_PORT" => Some(invalid_port.into()),
            _ => panic!("unexpected environment read"),
        });
        assert!(rejected.is_err(), "port {invalid_port:?}");
    }
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStringExt;
        for key in ["USERIO_HOST", "USERIO_PORT"] {
            assert!(parse_startup_port(&args, |name| {
                (name == key).then(|| OsString::from_vec(vec![0xff]))
            })
            .is_err());
        }
    }
}

#[test]
fn health_is_only_process_health_and_readiness_stays_closed() {
    let health = route("GET", "/healthz");
    assert_eq!(health.status, 200);
    assert_eq!(
        health.body,
        json!({"status":"ok","service":"userio-native-server"})
    );
    let ready = route("GET", "/readyz");
    assert_eq!(ready.status, 503);
    assert_eq!(
        ready.body,
        json!({"status":"unavailable","error":"dependencies_unavailable"})
    );
}

#[test]
fn no_data_route_or_alternate_path_is_admitted() {
    for path in [
        "/",
        "/mcp",
        "/v1/conversations",
        "/v1/runtime",
        "/v1/accounts",
        "/healthz?x=1",
        "/healthz/",
        "/%68ealthz",
        "http://127.0.0.1/healthz",
    ] {
        let reply = route("GET", path);
        assert_eq!(reply.status, 404, "{path}");
        assert_eq!(reply.body, json!({"error":"route_not_available"}));
    }
    for method in ["POST", "PUT", "DELETE", "OPTIONS", "HEAD"] {
        let reply = route(method, "/healthz");
        assert_eq!(reply.status, 405);
        assert_eq!(reply.body, json!({"error":"method_not_allowed"}));
    }
}

#[cfg(target_os = "linux")]
#[test]
fn real_idle_listener_exits_cleanly_on_term_and_int() {
    use std::{io::{BufRead, BufReader}, process::{Child, Command, Stdio}, sync::mpsc, thread, time::{Duration, Instant}};
    struct OwnedChild(Child);
    impl Drop for OwnedChild {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
    for (signal, legacy_mode) in [
        (libc::SIGTERM, false),
        (libc::SIGINT, false),
        (libc::SIGTERM, true),
    ] {
        let mut command = Command::new(env!("CARGO_BIN_EXE_userio-native-server"));
        command.env_clear().stdout(Stdio::piped()).stderr(Stdio::null());
        if legacy_mode {
            command.arg("--legacy-loopback-env")
                .env("USERIO_HOST", "127.0.0.1")
                .env("USERIO_PORT", "0");
        } else {
            command.args(["--port", "0"]);
        }
        let mut child = OwnedChild(command.spawn().expect("start owned fixture"));
        let output = child.0.stdout.take().unwrap();
        let (send, receive) = mpsc::channel();
        thread::spawn(move || {
            let mut line = String::new();
            let result = BufReader::new(output).read_line(&mut line).map(|_| line);
            let _ = send.send(result);
        });
        let listener = receive.recv_timeout(Duration::from_secs(5)).expect("listener timeout").unwrap();
        assert!(listener.starts_with("USERIO_NATIVE_LISTEN=127.0.0.1:"));
        assert!(child.0.try_wait().unwrap().is_none());
        // SAFETY: send a single termination signal to this exact owned child;
        // before wait/reap its PID cannot be reused by an unrelated process.
        assert_eq!(unsafe { libc::kill(child.0.id() as libc::pid_t, signal) }, 0);
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            if let Some(status) = child.0.try_wait().expect("wait owned fixture") {
                assert!(status.success(), "signal {signal} exited {status}");
                break;
            }
            assert!(Instant::now() < deadline, "signal {signal} did not stop idle listener");
            thread::sleep(Duration::from_millis(20));
        }
    }
}
