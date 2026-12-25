use std::io::{self, BufReader};
use userio_agentcall_archive::{receive, Failure, Result};
fn run() -> Result<()> {
    let stdin = io::stdin();
    let stdout = io::stdout();
    let mut reader = BufReader::new(stdin.lock());
    let mut output = stdout.lock();
    match std::env::args().nth(1).as_deref() {
        Some("receive") => {
            receive::receive(receive::read_config(&mut reader)?, &mut reader, &mut output)
        }
        Some("prepare") => receive::prepare(receive::read_config(&mut reader)?, &mut output),
        _ => Err(Failure::Invalid),
    }
}
fn main() {
    if let Err(e) = run() {
        let _ = receive::response(
            &mut io::stdout().lock(),
            serde_json::json!({"status":"error","code":e.code()}),
        );
        std::process::exit(1);
    }
}
