use std::{io::{self, BufRead, BufReader, Read, Write}, net::TcpStream, process::{Child, Command, Stdio}, sync::{Arc, Mutex}};
use serde_json::json;
use userio_telegram_grammers::handover::{transition, transition_scoped, Outcome, StartFailure};

struct Owner { child: Child, server: Child, address:String }

fn start(root: &str, name: &'static str, database:&str, fail: bool) -> Option<Owner> {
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
    let mut server=Command::new(std::env::var("USERIO_CONNECTOR_BINARY").unwrap())
        .env("USERIO_CONNECTOR_DB",format!("{root}/{database}.sqlite"))
        .env("USERIO_CONNECTOR_USER","synthetic").env("USERIO_CONNECTOR_ACCOUNT","telegram:123")
        .env("USERIO_CONNECTOR_TOKEN_FILE",format!("{root}/token")).env("USERIO_CONNECTOR_ADDR","127.0.0.1:0")
        .env_remove("USERIO_CONNECTOR_VERIFIED_OWNER").stdout(Stdio::piped()).stderr(Stdio::null()).spawn().unwrap();
    let mut address=String::new();
    BufReader::new(server.stdout.take().unwrap()).read_line(&mut address).unwrap();
    if address.trim().is_empty() { server.wait().unwrap(); drop(child.stdin.take()); child.wait().unwrap(); return None; }
    Some(Owner { child,server,address:address.trim().into() })
}

fn stop(mut owner: Owner) {
    unsafe { unsafe extern "C" { fn kill(pid:i32, sig:i32)->i32; } assert_eq!(kill(owner.server.id() as i32,15),0); }
    assert!(owner.server.wait().unwrap().success());
    drop(owner.child.stdin.take());
    assert!(owner.child.wait().unwrap().success());
}

fn scoped_read(owner:&Owner)->Option<serde_json::Value> {
    let body=json!({"version":1,"request_id":"admission","account_ref":"telegram:123","operation":"channels.read","input":{"message_id":"fixture"}}).to_string();
    request(&owner.address,"POST","/v1/execute",&body)
}

fn request(address:&str,method:&str,path:&str,body:&str)->Option<serde_json::Value> {
    let mut stream=TcpStream::connect(address).ok()?;
    write!(stream,"{method} {path} HTTP/1.0\r\nHost: localhost\r\nAuthorization: Bearer synthetic\r\nContent-Length: {}\r\n\r\n{body}",body.len()).ok()?;
    let mut response=String::new(); stream.read_to_string(&mut response).ok()?;
    serde_json::from_str(response.split_once("\r\n\r\n")?.1).ok()
}

fn main() {
    let root = std::env::args().nth(1).unwrap();
    if std::env::args().nth(2).as_deref()==Some("receipt-barrier") {
        // Coordinator for the startup receipt barrier: run the guarded consumer as a child,
        // start the handover transition while its receipt is held by the test observer, and
        // prove candidate and rollback readback after the consumer finally releases.
        let args:Vec<_>=std::env::args().collect();
        let mut child=Command::new(&args[3]).args([&args[4],&args[5],"guarded-handover",&root,&args[6]])
            .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::inherit()).spawn().unwrap();
        let stdout=child.stdout.take().unwrap();
        let mut lines=BufReader::new(stdout).lines();
        while let Some(Ok(line))=lines.next() {
            println!("{line}"); io::stdout().flush().unwrap();
            if line=="child_received=true" { break; }
        }
        println!("transition_started=true"); io::stdout().flush().unwrap();
        enum Held { Guarded(Child), Connector(Owner) }
        let mut owner=Some(Held::Guarded(child));
        let lines=Mutex::new(lines);
        let stop_owner=|owner| match owner {
            Held::Connector(owner)=>{ stop(owner); Ok(()) },
            Held::Guarded(mut child)=>{
                child.stdin.as_mut().ok_or(())?.write_all(b"stop\n").map_err(|_| ())?;
                for line in &mut *lines.lock().map_err(|_| ())? { let line=line.map_err(|_| ())?; println!("{line}"); io::stdout().flush().map_err(|_| ())?; }
                child.wait().map_err(|_| ())?.success().then_some(()).ok_or(())
            }
        };
        let read=|owner:&Held| match owner { Held::Connector(owner)=>scoped_read(owner), Held::Guarded(_)=>None };
        let outcome=transition_scoped(&mut owner, &stop_owner,
            || start(&root,"candidate","candidate",false).map(Held::Connector).ok_or(StartFailure::Stopped), read, "fixture",
            || start(&root,"old","old",false).map(Held::Connector).ok_or(()));
        println!("candidate_read={}",matches!(outcome,Outcome::Candidate) && owner.as_ref().and_then(read).is_some_and(|v|v["result"]["message"]["body"]=="candidate"));
        let outcome=transition_scoped(&mut owner, &stop_owner,
            || start(&root,"candidate","bad",false).map(Held::Connector).ok_or(StartFailure::Stopped), read, "fixture",
            || start(&root,"old","old",false).map(Held::Connector).ok_or(()));
        println!("rollback_read={}",matches!(outcome,Outcome::RolledBack) && owner.as_ref().and_then(read).is_some_and(|v|v["result"]["message"]["body"]=="old"));
        if let Some(owner)=owner { stop_owner(owner).unwrap(); }
        return;
    }
    let active = Arc::new(Mutex::new(Some(start(&root, "old","old",false).unwrap())));
    let server = Arc::new(tiny_http::Server::http("127.0.0.1:0").unwrap());
    let address = server.server_addr().to_string();
    let state = active.clone(); let listener = server.clone();
    let thread = std::thread::spawn(move || while let Ok(mut incoming) = listener.recv() {
        match state.lock().unwrap().as_ref() {
            Some(owner) => {
                let method=incoming.method().as_str().to_owned(); let path=incoming.url().to_owned();
                let mut body=String::new(); incoming.as_reader().read_to_string(&mut body).unwrap();
                let value=request(&owner.address,&method,&path,&body).unwrap();
                let _=incoming.respond(tiny_http::Response::from_string(value.to_string()));
            },
            None => { let _=incoming.respond(tiny_http::Response::empty(503)); },
        }
    });
    println!("{}", json!({"url":format!("http://{address}")}));
    let mut releases=0;
    for line in io::stdin().lock().lines() {
        let command=line.unwrap();
        let mut owner=active.lock().unwrap();
        let result=match command.as_str() {
            "contended" => { assert!(start(&root, "candidate","candidate",false).is_none()); "incumbent-retained" },
            "success" | "restore-old" => {
                let next=if command == "success" { "candidate" } else { "old" };
                let previous=if command == "success" { "old" } else { "candidate" };
                let outcome=transition_scoped(&mut owner, |old| { stop(old); Ok(()) },
                    || start(&root,next,next,false).ok_or(StartFailure::Stopped), scoped_read, "fixture", || start(&root,previous,previous,false).ok_or(()));
                releases+=1;
                assert!(matches!(outcome, Outcome::Candidate)); next
            },
            "fail-candidate" => {
                let outcome=transition(&mut owner, |old| { stop(old); Ok(()) }, || {
                    start(&root,"candidate","candidate",true).ok_or(StartFailure::Stopped)
                }, || start(&root,"old","old",false).ok_or(()));
                releases+=1;
                match outcome { Outcome::RolledBack => "rolled-back", _ => "unavailable" }
            },
            "read-failure" => {
                let outcome=transition_scoped(&mut owner, |old| { stop(old); Ok(()) },
                    || start(&root,"candidate","bad",false).ok_or(StartFailure::Stopped), scoped_read, "fixture", || start(&root,"old","old",false).ok_or(()));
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
