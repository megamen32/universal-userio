//! `userio-mcp-facade --config facade.json`: MCP on stdin/stdout.

use std::io::{BufRead, Write};
use userio_mcp_facade::{config, facade::Facade, mcp};

fn config_path() -> Result<String, String> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.as_slice() {
        [flag, path] if flag == "--config" => Ok(path.clone()),
        _ => std::env::var("USERIO_MCP_FACADE_CONFIG")
            .map_err(|_| "usage: userio-mcp-facade --config <file>".to_string()),
    }
}

fn main() {
    let cfg = config_path()
        .and_then(|p| std::fs::read_to_string(&p).map_err(|e| format!("{p}: {e}")))
        .and_then(|raw| config::parse(&raw));
    let facade = match cfg {
        Ok(c) => Facade::new(c),
        Err(e) => {
            eprintln!("userio-mcp-facade: {e}");
            std::process::exit(2);
        }
    };
    let stdout = std::io::stdout();
    for line in std::io::stdin().lock().lines() {
        let Ok(line) = line else { break };
        if line.trim().is_empty() {
            continue;
        }
        if let Some(answer) = mcp::handle_line(&facade, &line) {
            let mut out = stdout.lock();
            if writeln!(out, "{answer}").and_then(|_| out.flush()).is_err() {
                break;
            }
        }
    }
}
