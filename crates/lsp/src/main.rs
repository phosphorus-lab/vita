mod documents;
mod wire;

use std::io::{self, BufRead, Write};
use std::process::ExitCode;

use serde_json::{Value, json};

use documents::Documents;

const PARSE_ERROR: i32 = -32700;
const INVALID_REQUEST: i32 = -32600;
const METHOD_NOT_FOUND: i32 = -32601;
const INVALID_PARAMS: i32 = -32602;
const SERVER_NOT_INITIALIZED: i32 = -32002;

#[derive(Default, PartialEq, Eq)]
enum State {
    #[default]
    Uninitialized,
    Running,
    Shutdown,
}

#[derive(Default)]
struct Server {
    state: State,
    documents: Documents,
}

impl Server {
    fn run(&mut self, mut input: impl BufRead, mut output: impl Write) -> io::Result<ExitCode> {
        while let Some(body) = wire::read_message(&mut input)? {
            match serde_json::from_slice::<Value>(&body) {
                Ok(message) => {
                    if is_message(&message)
                        && message.get("id").is_none()
                        && message["method"] == "exit"
                    {
                        return Ok(if self.state == State::Shutdown {
                            ExitCode::SUCCESS
                        } else {
                            ExitCode::FAILURE
                        });
                    }
                    for response in self.dispatch(&message) {
                        wire::write_message(&mut output, &response)?;
                    }
                }
                Err(_) => wire::write_message(
                    &mut output,
                    &error(&Value::Null, PARSE_ERROR, "Parse error"),
                )?,
            }
        }
        Ok(ExitCode::SUCCESS)
    }

    fn dispatch(&mut self, message: &Value) -> Vec<Value> {
        let id = message.get("id");
        if !is_message(message) {
            return vec![error(&Value::Null, INVALID_REQUEST, "Invalid request")];
        }
        let method = message["method"].as_str().unwrap();
        let params = &message["params"];

        if let Some(id) = id {
            return vec![self.request(id, method, params)];
        }
        if self.state == State::Running {
            return self.notification(method, params);
        }
        Vec::new()
    }

    fn request(&mut self, id: &Value, method: &str, params: &Value) -> Value {
        match (self.state == State::Uninitialized, method) {
            (true, "initialize") if params.is_object() => {
                self.state = State::Running;
                return success(
                    id,
                    json!({
                        "capabilities": {
                            "positionEncoding": "utf-16",
                            "textDocumentSync": {"openClose": true, "change": 1, "save": true},
                            "hoverProvider": true,
                            "definitionProvider": true
                        },
                        "serverInfo": {
                            "name": "vita-lsp",
                            "version": env!("CARGO_PKG_VERSION")
                        }
                    }),
                );
            }
            (true, "initialize") => return error(id, INVALID_PARAMS, "Invalid params"),
            (true, _) => {
                return error(id, SERVER_NOT_INITIALIZED, "Server not initialized");
            }
            (false, _) if self.state == State::Shutdown => {
                return error(id, INVALID_REQUEST, "Server has shut down");
            }
            (false, _) => {}
        }

        match method {
            "initialize" => error(id, INVALID_REQUEST, "Server is already initialized"),
            "shutdown" if params.is_null() => {
                self.state = State::Shutdown;
                success(id, Value::Null)
            }
            "shutdown" => error(id, INVALID_PARAMS, "Invalid params"),
            "textDocument/hover" | "textDocument/definition" => {
                if let (Some(uri), Some(line), Some(character)) = (
                    document_uri(params),
                    params["position"]["line"].as_u64(),
                    params["position"]["character"].as_u64(),
                ) {
                    success(
                        id,
                        if method == "textDocument/definition" {
                            self.documents.definition(uri, line, character)
                        } else {
                            self.documents.hover(uri, line, character)
                        },
                    )
                } else {
                    error(id, INVALID_PARAMS, "Invalid params")
                }
            }
            _ => error(id, METHOD_NOT_FOUND, "Method not found"),
        }
    }

    fn notification(&mut self, method: &str, params: &Value) -> Vec<Value> {
        if method == "initialized" {
            return Vec::new();
        }
        let Some(uri) = document_uri(params) else {
            return Vec::new();
        };
        let document = &params["textDocument"];
        match method {
            "textDocument/didOpen" => {
                if let (Some(text), Some(version)) =
                    (document["text"].as_str(), document["version"].as_i64())
                {
                    return self.documents.open(uri, text, version);
                }
            }
            "textDocument/didChange" => {
                if let (Some(changes), Some(version)) = (
                    params["contentChanges"].as_array(),
                    document["version"].as_i64(),
                ) && !changes.is_empty()
                    && changes.iter().all(|change| {
                        change.get("range").is_none()
                            && change.get("rangeLength").is_none()
                            && change["text"].is_string()
                    })
                {
                    let text = changes.last().unwrap()["text"].as_str().unwrap();
                    return self.documents.change(uri, text, version);
                }
            }
            "textDocument/didClose" => return self.documents.close(uri),
            "textDocument/didSave" => return self.documents.save(uri),
            _ => {}
        }
        Vec::new()
    }
}

fn is_message(message: &Value) -> bool {
    message["jsonrpc"] == "2.0"
        && message["method"].is_string()
        && message
            .get("id")
            .is_none_or(|id| id.is_string() || id.is_null() || id.is_i64() || id.is_u64())
}

fn document_uri(params: &Value) -> Option<&str> {
    params["textDocument"]["uri"].as_str()
}

fn success(id: &Value, result: Value) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "result": result})
}

fn error(id: &Value, code: i32, message: &str) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}})
}

fn main() -> ExitCode {
    match Server::default().run(io::stdin().lock(), io::stdout().lock()) {
        Ok(code) => code,
        Err(error) => {
            eprintln!("vita-lsp: {error}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn serves_framed_messages_across_parse_errors_and_shutdown() {
        let mut input = Vec::new();
        input.extend_from_slice(b"Content-Length: 1\r\n\r\n{");
        for message in [
            json!({"jsonrpc": "2.0", "id": 1, "method": "textDocument/hover"}),
            json!({"jsonrpc": "2.0", "id": "เริ่ม", "method": "initialize", "params": {}}),
            json!({"jsonrpc": "2.0", "method": "initialized", "params": {}}),
            json!({"jsonrpc": "2.0", "id": 2, "method": "textDocument/hover"}),
            json!({"jsonrpc": "2.0", "id": 3, "method": "unknown"}),
            json!({"jsonrpc": "2.0", "id": 4, "method": "shutdown"}),
            json!({"jsonrpc": "2.0", "id": 5, "method": "unknown"}),
            json!({"jsonrpc": "2.0", "method": "exit"}),
        ] {
            wire::write_message(&mut input, &message).unwrap();
        }
        let mut output = Vec::new();
        let exit = Server::default()
            .run(input.as_slice(), &mut output)
            .unwrap();
        assert_eq!(exit, ExitCode::SUCCESS);
        let mut output = output.as_slice();
        let responses: Vec<Value> = std::iter::from_fn(|| wire::read_message(&mut output).unwrap())
            .map(|body| serde_json::from_slice(&body).unwrap())
            .collect();
        assert_eq!(responses.len(), 7);
        assert_eq!(responses[0]["id"], Value::Null);
        assert_eq!(responses[0]["error"]["code"], PARSE_ERROR);
        assert_eq!(responses[1]["error"]["code"], SERVER_NOT_INITIALIZED);
        assert_eq!(responses[2]["id"], "เริ่ม");
        assert_eq!(
            responses[2]["result"]["capabilities"]["positionEncoding"],
            "utf-16"
        );
        assert_eq!(responses[3]["error"]["code"], INVALID_PARAMS);
        assert_eq!(responses[4]["error"]["code"], METHOD_NOT_FOUND);
        assert_eq!(responses[5], success(&json!(4), Value::Null));
        assert_eq!(responses[6]["error"]["code"], INVALID_REQUEST);
    }

    #[test]
    fn exit_before_shutdown_fails_without_writing_a_response() {
        let mut input = Vec::new();
        let mut output = Vec::new();
        wire::write_message(&mut input, &json!({"jsonrpc": "2.0", "method": "exit"})).unwrap();
        assert_eq!(
            Server::default()
                .run(input.as_slice(), &mut output)
                .unwrap(),
            ExitCode::FAILURE
        );
        assert!(output.is_empty());
    }
}
