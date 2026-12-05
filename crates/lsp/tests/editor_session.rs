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
    assert_eq!(response(2)["contents"]["value"], "$score: i64");
    assert_eq!(
        response(2)["range"],
        json!({"start":{"line":1,"character":column},"end":{"line":1,"character":column+5}})
    );
    assert_eq!(response(3)["contents"]["value"], "$score: bool");
    assert_eq!(response(4)["contents"]["value"], "$score: bool");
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
            .any(|m| m["id"] == 2 && m["result"]["contents"]["value"] == "$value: bool")
    );
    assert!(messages.iter().any(|m| m["params"]["uri"] == a
        && m["params"]["version"] == 2
        && m["params"]["diagnostics"] == json!([])));
}

#[test]
fn hover_and_definition_follow_scopes_and_live_imports() {
    let root = url::Url::from_directory_path(std::env::temp_dir().join("vita nav 🌙")).unwrap();
    let app = root.join("main.vita").unwrap();
    let lib = root.join("helpers.vita").unwrap();
    let source = "#helpers;\n$x = 1;\n? true { $x = false; print(x); }\nprint(helpers::add(x, 3));";
    let library = "// Adds a delta.\n@fn add(x: i32, n: i32) -> i32 { x + n }";
    let request = |id, method: &str, uri: &url::Url, line, character| {
        json!({
        "jsonrpc":"2.0","id":id,"method":format!("textDocument/{method}"),
        "params":{"textDocument":{"uri":uri.as_str()},"position":{"line":line,"character":character}}})
    };
    let msgs = session(vec![
        json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}),
        open(lib.as_str(), library),
        open(app.as_str(), source),
        request(2, "definition", &app, 2, 27),
        request(3, "definition", &app, 3, 19),
        request(4, "hover", &app, 3, 16),
        request(5, "definition", &app, 3, 16),
        request(6, "definition", &lib, 1, 37),
        request(7, "hover", &app, 2, 27),
        change(lib.as_str(), &format!("\n{library}"), 2),
        request(8, "definition", &app, 3, 16),
        request(9, "definition", &app, 2, 30),
        json!({"jsonrpc":"2.0","id":10,"method":"shutdown","params":null}),
        notification("exit", Value::Null),
    ]);
    let response = |id| {
        &msgs
            .iter()
            .find(|m| m.get("id") == Some(&json!(id)))
            .unwrap()["result"]
    };
    let target = |uri: &url::Url, line, col, len| {
        json!({"uri":uri.as_str(),"range":{
        "start":{"line":line,"character":col},"end":{"line":line,"character":col+len}}})
    };
    assert_eq!(response(2), &target(&app, 2, 10, 1));
    assert_eq!(response(3), &target(&app, 1, 1, 1));
    assert_eq!(
        response(4)["contents"]["value"],
        "@fn add(x: i32, n: i32) -> i32\n\nAdds a delta."
    );
    assert_eq!(response(5), &target(&lib, 1, 4, 3));
    assert_eq!(response(6), &target(&lib, 1, 16, 1));
    assert_eq!(response(7)["contents"]["value"], "$x: bool");
    assert_eq!(response(8), &target(&lib, 2, 4, 3));
    assert_eq!(response(9), &Value::Null);
}

#[test]
fn bootstrap_abi_navigation_finds_the_native_definition() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(2)
        .unwrap();
    let uri = url::Url::from_file_path(root.join("runtime/bootstrap/host_services.vita")).unwrap();
    let source = "fn sample(a: usize) -> i64 { entropy_read(a, a) }";
    let params = json!({"textDocument":{"uri":uri.as_str()},
        "position":{"line":0,"character":source.find("entropy_read").unwrap()}});
    let messages = session(vec![
        json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}),
        open(uri.as_str(), source),
        json!({"jsonrpc":"2.0","id":2,"method":"textDocument/hover","params":params}),
        json!({"jsonrpc":"2.0","id":3,"method":"textDocument/definition","params":params}),
        json!({"jsonrpc":"2.0","id":4,"method":"shutdown","params":null}),
        notification("exit", Value::Null),
    ]);
    let result = |id| {
        &messages
            .iter()
            .find(|m| m.get("id") == Some(&json!(id)))
            .unwrap()["result"]
    };
    assert!(
        result(2)["contents"]["value"]
            .as_str()
            .unwrap()
            .contains("fn entropy_read(usize, usize) -> i64")
    );
    let path = root.join("crates/codegen/src/host_services_abi.ll");
    assert_eq!(
        result(3)["uri"],
        url::Url::from_file_path(&path).unwrap().as_str()
    );
    let text = std::fs::read_to_string(path).unwrap();
    let start = &result(3)["range"]["start"];
    let line = text
        .lines()
        .nth(start["line"].as_u64().unwrap() as usize)
        .unwrap();
    assert!(
        line[start["character"].as_u64().unwrap() as usize..]
            .starts_with("__vita_raw_entropy_read(")
    );
}
