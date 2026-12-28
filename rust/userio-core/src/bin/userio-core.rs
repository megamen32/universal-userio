//! One trusted local JSON-lines bridge; use one supervised process, not one
//! subprocess or network request per transformation. No effects or secrets.
use std::io::{self, BufRead, Read, Write};
use serde_json::{json, Value};

const MAX_LINE_BYTES: u64 = 8 * 1024 * 1024;

fn main() -> io::Result<()> {
    let stdin = io::stdin();
    let mut input = stdin.lock();
    let stdout = io::stdout();
    let mut output = stdout.lock();
    loop {
        let mut line = Vec::new();
        let size = (&mut input).take(MAX_LINE_BYTES + 1).read_until(b'\n', &mut line)?;
        if size == 0 { return Ok(()) }
        if size as u64 > MAX_LINE_BYTES {
            // No partial request execution. The supervising transport owns
            // input limits and may reopen the bridge after a framing error.
            return Err(io::Error::new(io::ErrorKind::InvalidData, "core request exceeds framing bound"));
        }
        let response = match serde_json::from_slice::<Value>(&line) {
            Ok(request) => userio_core::command::execute_pure(&request),
            Err(_) => json!({"version":1,"request_id":null,"ok":false,"error":{"code":"invalid_request"}}),
        };
        serde_json::to_writer(&mut output, &response).map_err(io::Error::other)?;
        output.write_all(b"\n")?;
        output.flush()?;
    }
}
