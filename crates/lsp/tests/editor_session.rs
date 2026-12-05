use std::io::{BufRead, BufReader, Read, Write};
use std::process::{Command, Stdio};

use serde_json::{Value, json};

fn notification(method: &str, params: Value) -> Value {
    json!({"jsonrpc":"2.0","method":method,"params":params})
}

fn open(uri: &str, text: &str) -> Value {
    notification(
        "textDocument/didOpen",
        json!({"textDocument":{"uri":uri,"languageId":"vita","version":1,"text":text}}),
    )
}

fn change(uri: &str, text: &str, version: i64) -> Value {
    notification(
        "textDocument/didChange",
        json!({"textDocument":{"uri":uri,"version":version},"contentChanges":[{"text":text}]}),
    )
}

fn session(messages: Vec<Value>) -> Vec<Value> {
    let mut child = Command::new(env!("CARGO_BIN_EXE_vita-lsp"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    for message in messages {
        let data = serde_json::to_vec(&message).unwrap();
        write!(input, "Content-Length: {}\r\n\r\n", data.len()).unwrap();
        input.write_all(&data).unwrap();
    }
    drop(input);
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success());
    let mut reader = BufReader::new(output.stdout.as_slice());
    let mut result = vec![];
    while !reader.fill_buf().unwrap().is_empty() {
        let mut header = String::new();
        reader.read_line(&mut header).unwrap();
        let length = header
            .trim()
            .strip_prefix("Content-Length: ")
            .unwrap()
            .parse()
            .unwrap();
        let mut separator = String::new();
        reader.read_line(&mut separator).unwrap();
        assert_eq!(separator, "\r\n");
        let mut bytes = vec![0; length];
        reader.read_exact(&mut bytes).unwrap();
        result.push(serde_json::from_slice(&bytes).unwrap());
    }
    result
}

#[test]
fn live_imports_diagnostics_and_utf16_hover() {
    let root = url::Url::from_directory_path(
        std::env::temp_dir().join(format!("vita lsp {} ไทย", std::process::id())),
    )
    .unwrap();
    let lib = root.join("helpers.vita").unwrap().to_string();
    let app = root.join("main.vita").unwrap().to_string();
    let text = "#helpers;\r\n$label = \"🌱\"; $score = helpers::seed(); print(score);";
    let tail = text.lines().nth(1).unwrap();
    let column = tail[..tail.rfind("score").unwrap()].encode_utf16().count();
    let hover = |id| {
        json!({"jsonrpc":"2.0","id":id,"method":"textDocument/hover",
        "params":{"textDocument":{"uri":app},"position":{"line":1,"character":column}}})
    };
    let messages = session(vec![
        json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"capabilities":{}}}),
        notification("initialized", json!({})),
        open(&lib, "@fn seed() { 12i64 }"),
        open(&app, text),
        hover(2),
        change(&lib, "@fn seed() { true }", 2),
        hover(3),
        change(&app, "$label = \"🌱\"; $score: i32 = false;", 2),
        change(&app, text, 3),
        hover(4),
        notification("textDocument/didClose", json!({"textDocument":{"uri":app}})),
        hover(5),
        json!({"jsonrpc":"2.0","id":6,"method":"shutdown","params":null}),
        notification("exit", Value::Null),
    ]);
    let response = |id| {
        &messages
            .iter()
            .find(|m| m.get("id") == Some(&json!(id)))
            .unwrap()["result"]
    };
    assert_eq!(response(2)["contents"]["value"], "i64");
    assert_eq!(
        response(2)["range"],
        json!({"start":{"line":1,"character":column},"end":{"line":1,"character":column+5}})
    );
    assert_eq!(response(3)["contents"]["value"], "bool");
    assert_eq!(response(4)["contents"]["value"], "bool");
    assert!(response(5).is_null());
    let diagnostics = |version| {
        &messages
            .iter()
            .find(|m| {
                m["method"] == "textDocument/publishDiagnostics"
                    && m["params"]["uri"] == app
                    && m["params"]["version"] == version
            })
            .unwrap()["params"]["diagnostics"]
    };
    let error = &diagnostics(2)[0];
    assert!(error["message"].as_str().unwrap().contains("expected i32"));
    let prefix = "$label = \"🌱\"; $score: i32 = ";
    assert_eq!(
        error["range"]["start"],
        json!({"line":0,"character":prefix.encode_utf16().count()})
    );
    assert_eq!(diagnostics(3), &json!([]));
}

#[test]
fn untitled_documents_keep_separate_semantic_results() {
    let a = "untitled:Untitled-1";
    let b = "untitled:Untitled-2";
    let messages = session(vec![
        json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}),
        open(a, "$value: i32 = false;"),
        open(b, "$value = true; print(value);"),
        json!({"jsonrpc":"2.0","id":2,"method":"textDocument/hover","params":{
            "textDocument":{"uri":b},"position":{"line":0,"character":22}}}),
        change(a, "$value: i32 = 1;", 2),
        json!({"jsonrpc":"2.0","id":3,"method":"shutdown","params":null}),
        notification("exit", Value::Null),
    ]);
    assert!(messages.iter().any(|m| {
        m["params"]["uri"] == a
            && m["params"]["diagnostics"][0]["message"]
                .as_str()
                .is_some_and(|s| s.contains("expected i32"))
    }));
    assert!(
        messages
            .iter()
            .any(|m| m["id"] == 2 && m["result"]["contents"]["value"] == "bool")
    );
    assert!(messages.iter().any(|m| m["params"]["uri"] == a
        && m["params"]["version"] == 2
        && m["params"]["diagnostics"] == json!([])));
}
