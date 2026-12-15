use std::{io::{self, BufRead, BufReader, Read, Write}, process::{Child, Command, Stdio}, sync::{Arc, Mutex}};
use serde_json::{json, Value};
use userio_telegram_grammers::handover::{transition, Outcome, StartFailure};

struct Owner { child: Child, name: &'static str }

fn start(root: &str, name: &'static str, fail: bool) -> Option<Owner> {
    let mut command = if name == "old" {
        let mut c = Command::new("node");
        c.arg("tests/ownership_process.mjs");
        c
    } else { Command::new(std::env::var("USERIO_RUST_LOCK_FIXTURE").unwrap()) };
    command.args([root, "account", "telegram:123", "2a"]);
    if fail { command.arg("fail-before-ready"); }
    let mut child = command
        .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().unwrap();
    let mut line = String::new();
    BufReader::new(child.stdout.take().unwrap()).read_line(&mut line).unwrap();
    if line.trim() != "held" { child.wait().unwrap(); return None; }
    Some(Owner { child, name })
}

fn stop(mut owner: Owner) {
    drop(owner.child.stdin.take());
    assert!(owner.child.wait().unwrap().success());
}

fn main() {
    let root = std::env::args().nth(1).unwrap();
    let active = Arc::new(Mutex::new(Some(start(&root, "old",false).unwrap())));
    let server = Arc::new(tiny_http::Server::http("127.0.0.1:0").unwrap());
    let address = server.server_addr().to_string();
    let state = active.clone(); let listener = server.clone();
    let thread = std::thread::spawn(move || while let Ok(request) = listener.recv() {
        let mut request = request;
        let body = if request.url() == "/v1/capabilities" {
            json!({"version":1,"capabilities":["channels.read"]})
        } else {
            let mut data = String::new(); request.as_reader().read_to_string(&mut data).unwrap();
            let input: Value = serde_json::from_str(&data).unwrap();
            match state.lock().unwrap().as_ref() {
                Some(owner) => json!({"version":1,"request_id":input["request_id"],"ok":true,"result":{"text":owner.name}}),
                None => json!({"version":1,"request_id":input["request_id"],"ok":false,"error":{"code":"unavailable"}}),
            }
        };
        let _ = request.respond(tiny_http::Response::from_string(body.to_string()));
    });
    println!("{}", json!({"url":format!("http://{address}")}));
    let mut releases=0;
    for line in io::stdin().lock().lines() {
        let command=line.unwrap();
        let mut owner=active.lock().unwrap();
        let result=match command.as_str() {
            "contended" => { assert!(start(&root, "candidate",false).is_none()); "incumbent-retained" },
            "success" | "restore-old" => {
                let next=if command == "success" { "candidate" } else { "old" };
                let previous=if command == "success" { "old" } else { "candidate" };
                let outcome=transition(&mut owner, |old| { stop(old); Ok(()) },
                    || start(&root,next,false).ok_or(StartFailure::Stopped), || start(&root,previous,false).ok_or(()));
                releases+=1;
                assert!(matches!(outcome, Outcome::Candidate)); next
            },
            "fail-candidate" => {
                let outcome=transition(&mut owner, |old| { stop(old); Ok(()) }, || {
                    start(&root,"candidate",true).ok_or(StartFailure::Stopped)
                }, || start(&root,"old",false).ok_or(()));
                releases+=1;
                match outcome { Outcome::RolledBack => "rolled-back", _ => "unavailable" }
            },
            "evidence" => { println!("{}",json!({"orderly_releases":releases})); continue; },
            _ => panic!("invalid fixture command"),
        };
        println!("{}",json!({"outcome":result})); io::stdout().flush().unwrap();
    }
    if let Some(owner)=active.lock().unwrap().take() { stop(owner); }
    server.unblock(); thread.join().unwrap();
}
