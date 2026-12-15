//! `ntek-lsp`: the ntek language server (LSP over stdio).

use std::io::{self, BufRead, Write};

use ntek::lsp::Server;
use ntek::{Value, json};

fn main() {
    // Deeply nested source recurses on the native stack; give the server a
    // large one (Windows main threads only have 1 MiB).
    match std::thread::Builder::new()
        .stack_size(ntek::limits::RECOMMENDED_STACK_BYTES)
        .spawn(serve)
    {
        Ok(handle) => {
            if handle.join().is_err() {
                std::process::exit(101);
            }
        }
        Err(_) => serve(),
    }
}

fn serve() {
    let stdin = io::stdin();
    let mut input = stdin.lock();
    let stdout = io::stdout();
    let mut output = stdout.lock();
    let mut server = Server::new();

    loop {
        let body = match read_message(&mut input) {
            Ok(Some(body)) => body,
            Ok(None) => break, // client closed the pipe
            Err(e) => {
                eprintln!("ntek-lsp: {e}");
                break;
            }
        };
        let message = match json::parse(&body) {
            Ok(v) => v,
            Err(e) => {
                eprintln!("ntek-lsp: ignoring malformed message: {e}");
                continue;
            }
        };
        for reply in server.handle(&message) {
            if let Err(e) = write_message(&mut output, &reply) {
                eprintln!("ntek-lsp: cannot write to the client: {e}");
                std::process::exit(1);
            }
        }
        if let Some(code) = server.exit_code() {
            std::process::exit(code);
        }
    }
    std::process::exit(server.exit_code().unwrap_or(1));
}

/// Read one `Content-Length`-framed message body.
fn read_message<R: BufRead>(input: &mut R) -> io::Result<Option<String>> {
    let mut length: Option<usize> = None;
    loop {
        let mut line = String::new();
        if input.read_line(&mut line)? == 0 {
            return Ok(None);
        }
        let line = line.trim_end().to_ascii_lowercase();
        if line.is_empty() {
            break;
        }
        if let Some(value) = line.strip_prefix("content-length:") {
            length = value.trim().parse::<usize>().ok();
        }
    }
    let Some(n) = length else {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "missing Content-Length header",
        ));
    };
    let mut buf = vec![0u8; n];
    input.read_exact(&mut buf)?;
    String::from_utf8(buf)
        .map(Some)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
}

fn write_message<W: Write>(out: &mut W, message: &Value) -> io::Result<()> {
    let body = message
        .to_json()
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e.to_string()))?;
    write!(out, "Content-Length: {}\r\n\r\n{}", body.len(), body)?;
    out.flush()
}
