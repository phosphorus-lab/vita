use std::io::{self, BufRead, Read, Write};

use serde_json::Value;

pub(crate) fn read_message(input: &mut impl BufRead) -> io::Result<Option<Vec<u8>>> {
    let mut content_length = None;
    let mut header = String::new();
    let mut has_headers = false;

    loop {
        header.clear();
        if input.read_line(&mut header)? == 0 {
            return if has_headers {
                Err(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    "incomplete LSP header",
                ))
            } else {
                Ok(None)
            };
        }
        has_headers = true;
        if header == "\r\n" || header == "\n" {
            break;
        }
        let (name, value) = header
            .split_once(':')
            .ok_or_else(|| invalid_header("malformed LSP header"))?;
        if name.eq_ignore_ascii_case("Content-Length") {
            if content_length.is_some() {
                return Err(invalid_header("duplicate LSP Content-Length"));
            }
            content_length = Some(
                value
                    .trim()
                    .parse::<usize>()
                    .map_err(|_| invalid_header("invalid LSP Content-Length"))?,
            );
        }
    }

    let length = content_length.ok_or_else(|| invalid_header("missing LSP Content-Length"))?;
    let mut body = Vec::new();
    input.take(length as u64).read_to_end(&mut body)?;
    if body.len() != length {
        return Err(io::Error::new(
            io::ErrorKind::UnexpectedEof,
            "incomplete LSP message",
        ));
    }
    Ok(Some(body))
}

pub(crate) fn write_message(output: &mut impl Write, message: &Value) -> io::Result<()> {
    let body = serde_json::to_vec(message)?;
    write!(output, "Content-Length: {}\r\n\r\n", body.len())?;
    output.write_all(&body)?;
    output.flush()
}

fn invalid_header(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}
