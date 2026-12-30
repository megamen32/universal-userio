use serde_json::json;
use userio_native_server::{parse_port, route};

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
    for signal in [libc::SIGTERM, libc::SIGINT] {
        let mut child = OwnedChild(Command::new(env!("CARGO_BIN_EXE_userio-native-server"))
            .args(["--port", "0"]).stdout(Stdio::piped()).stderr(Stdio::null())
            .spawn().expect("start owned fixture"));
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
