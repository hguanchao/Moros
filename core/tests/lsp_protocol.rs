use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use moros_core::lsp::{
    DEFAULT_MAX_MESSAGE_BYTES, LspDiagnostic, LspDiagnosticCode, LspDocumentChange, LspLocation,
    LspMessageReader, LspPosition, LspProtocolError, LspRange, LspTextDocumentIdentifier,
    LspTextEdit, LspWorkspaceEdit, from_lsp_uri, parse_diagnostics, parse_locations,
    parse_workspace_edit, serialize_lsp_message, to_lsp_uri,
};

fn position(line: u64, character: u64) -> LspPosition {
    LspPosition { line, character }
}

fn range(start_line: u64, start_character: u64) -> LspRange {
    LspRange {
        start: position(start_line, start_character),
        end: position(start_line, start_character + 1),
    }
}

fn location(uri: &str, line: u64, character: u64) -> LspLocation {
    LspLocation {
        uri: uri.to_owned(),
        range: range(line, character),
    }
}

fn frame(value: &Value) -> String {
    serialize_lsp_message(value)
}

#[test]
fn protocol_public_reexports_and_round_trip() {
    let sample_path: PathBuf = if cfg!(windows) {
        PathBuf::from(r"C:\workspace\protocol sample.ts")
    } else {
        PathBuf::from("/workspace/protocol sample.ts")
    };
    let path: &Path = sample_path.as_path();
    let uri = to_lsp_uri(path);
    assert_eq!(uri, moros_core::tools::to_lsp_uri(path));
    assert_eq!(from_lsp_uri(&uri).as_deref(), Some(path));
    assert_eq!(from_lsp_uri(&uri), moros_core::tools::from_lsp_uri(&uri));

    let from_protocol: LspLocation = LspLocation {
        uri: uri.clone(),
        range: range(1, 2),
    };
    let from_tools: moros_core::tools::LspLocation = from_protocol.clone();
    let back_to_protocol: LspLocation = from_tools;
    assert_eq!(back_to_protocol, from_protocol);
    let tool_position = moros_core::tools::LspPosition {
        line: 3,
        character: 4,
    };
    let protocol_position: LspPosition = tool_position;
    assert_eq!(protocol_position, position(3, 4));
    let _: moros_core::tools::LspWorkspaceEdit = LspWorkspaceEdit::default();

    let response = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "result": [
            {
                "uri": uri,
                "range": {"start": {"line": 1, "character": 2}, "end": {"line": 1, "character": 3}}
            }
        ]
    });
    let serialized = serialize_lsp_message(&response);
    let body = serde_json::to_string(&response).unwrap();
    assert_eq!(
        serialized,
        format!(
            "Content-Length: {}\r\nContent-Type: application/vscode-jsonrpc; charset=utf-8\r\n\r\n{body}",
            body.len()
        )
    );

    let mut reader = LspMessageReader::new();
    let mut messages = Vec::new();
    reader
        .push(serialized, |message| messages.push(message))
        .unwrap();
    assert_eq!(messages, [response]);
    assert_eq!(
        parse_locations(&messages[0]["result"]),
        [location(&uri, 1, 2)]
    );
}

#[test]
fn stream_fixture_responses_parse_locations_diagnostics_workspace_edits() {
    let edit_range = json!({
        "start": {"line": 4, "character": 1},
        "end": {"line": 4, "character": 5}
    });
    let responses = [
        json!({
            "jsonrpc": "2.0",
            "id": 11,
            "result": [
                {
                    "targetUri": "file:///workspace/a.ts",
                    "targetRange": {"start": {"line": 10, "character": 0}, "end": {"line": 10, "character": 20}},
                    "targetSelectionRange": {"start": {"line": 10, "character": 4}, "end": {"line": 10, "character": 9}}
                },
                {
                    "uri": "file:///workspace/b.ts",
                    "range": {"start": {"line": 2, "character": 1}, "end": {"line": 2, "character": 2}}
                },
                "ignored"
            ]
        }),
        json!({
            "jsonrpc": "2.0",
            "id": 12,
            "result": {
                "uri": "file:///workspace/single.ts",
                "range": {"start": {"line": 7, "character": 8}, "end": {"line": 7, "character": 9}}
            }
        }),
        json!({
            "jsonrpc": "2.0",
            "id": 13,
            "result": {
                "kind": "full",
                "items": [
                    {
                        "range": {"start": {"line": 0, "character": 0}, "end": {"line": 0, "character": 1}},
                        "severity": 1,
                        "code": "TS1005",
                        "source": "typescript",
                        "message": "',' expected."
                    },
                    {
                        "range": {"start": {"line": 3, "character": 0}, "end": {"line": 3, "character": 1}},
                        "severity": 2,
                        "code": 42,
                        "message": "数值诊断"
                    }
                ]
            }
        }),
        json!({
            "jsonrpc": "2.0",
            "id": 14,
            "result": {
                "changes": {
                    "file:///workspace/z.ts": [
                        {"range": edit_range, "newText": "zed"}
                    ]
                },
                "documentChanges": [
                    {
                        "textDocument": {"uri": "file:///workspace/a.ts", "version": 2},
                        "edits": [
                            {"range": edit_range, "newText": "alpha"}
                        ]
                    }
                ]
            }
        }),
        json!({
            "jsonrpc": "2.0",
            "method": "window/logMessage",
            "params": {"type": 3, "message": "你好，LSP"}
        }),
    ];

    let mut stream = Vec::new();
    for response in &responses {
        stream.extend_from_slice(frame(response).as_bytes());
    }
    let mut reader = LspMessageReader::new();
    let mut messages = Vec::new();
    for chunk in stream.chunks(7) {
        reader
            .push(chunk, |message| messages.push(message))
            .unwrap();
    }
    assert_eq!(messages, responses);

    assert_eq!(
        parse_locations(&messages[0]["result"]),
        [
            LspLocation {
                uri: "file:///workspace/a.ts".to_owned(),
                range: LspRange {
                    start: position(10, 4),
                    end: position(10, 9),
                },
            },
            location("file:///workspace/b.ts", 2, 1)
        ]
    );
    assert_eq!(
        parse_locations(&messages[1]["result"]),
        [location("file:///workspace/single.ts", 7, 8)]
    );

    let diagnostics = parse_diagnostics(&messages[2]["result"]);
    assert_eq!(
        diagnostics,
        [
            LspDiagnostic {
                range: range(0, 0),
                severity: Some(1.0),
                code: Some(LspDiagnosticCode::String("TS1005".to_owned())),
                source: Some("typescript".to_owned()),
                message: "',' expected.".to_owned(),
            },
            LspDiagnostic {
                range: range(3, 0),
                severity: Some(2.0),
                code: Some(LspDiagnosticCode::Number(42.into())),
                source: None,
                message: "数值诊断".to_owned(),
            },
        ]
    );

    let edit = parse_workspace_edit(&messages[3]["result"]);
    let mut expected_changes = BTreeMap::new();
    expected_changes.insert(
        "file:///workspace/z.ts".to_owned(),
        vec![LspTextEdit {
            range: LspRange {
                start: position(4, 1),
                end: position(4, 5),
            },
            new_text: "zed".to_owned(),
        }],
    );
    assert_eq!(
        edit,
        LspWorkspaceEdit {
            changes: Some(expected_changes),
            document_changes: Some(vec![LspDocumentChange {
                text_document: Some(LspTextDocumentIdentifier {
                    uri: "file:///workspace/a.ts".to_owned(),
                    version: Some(2),
                }),
                edits: vec![LspTextEdit {
                    range: LspRange {
                        start: position(4, 1),
                        end: position(4, 5),
                    },
                    new_text: "alpha".to_owned(),
                }],
            }]),
        }
    );
    assert_eq!(messages[4]["method"], "window/logMessage");
    assert_eq!(messages[4]["params"]["message"], "你好，LSP");
}

#[test]
fn protocol_errors_surface_through_public_reader() {
    let missing = LspMessageReader::new()
        .push("X-Test: 1\r\n\r\n{}".as_bytes(), |_| {})
        .unwrap_err();
    assert_eq!(missing, LspProtocolError::MissingContentLength);
    assert_eq!(missing.to_string(), "LSP message is missing Content-Length");

    for raw in [
        "Content-Length: nope\r\n\r\n",
        "X-Content-Length: 1\r\nContent-Length: -2\r\n\r\n",
        "content-length: 12abc\r\n\r\n",
    ] {
        let error = LspMessageReader::new()
            .push(raw.as_bytes(), |_| {})
            .unwrap_err();
        assert_eq!(error, LspProtocolError::InvalidContentLength, "{raw}");
        assert_eq!(error.to_string(), "Invalid LSP Content-Length");
    }

    let exceeded = LspMessageReader::with_max_bytes(8)
        .push("Content-Length: 2\r\n\r\n{}".as_bytes(), |_| {})
        .unwrap_err();
    assert_eq!(exceeded, LspProtocolError::BufferExceeded);

    let mut reader = LspMessageReader::new();
    let mut received = Vec::new();
    let mut stream = frame(&json!({"jsonrpc": "2.0", "id": 1, "result": null})).into_bytes();
    stream.extend_from_slice(b"Content-Length: 4\r\n\r\n{bad");
    let error = reader
        .push(stream, |message| received.push(message))
        .unwrap_err();
    assert!(matches!(error, LspProtocolError::InvalidJson(_)));
    assert_eq!(
        received,
        [json!({"jsonrpc": "2.0", "id": 1, "result": null})]
    );

    let mut next = Vec::new();
    reader
        .push(
            frame(&json!({"jsonrpc": "2.0", "id": 2, "result": []})),
            |message| next.push(message),
        )
        .unwrap();
    assert_eq!(next, [json!({"jsonrpc": "2.0", "id": 2, "result": []})]);
}

#[test]
fn default_reader_limit_and_custom_limit_boundary() {
    assert_eq!(DEFAULT_MAX_MESSAGE_BYTES, 16 * 1024 * 1024);
    assert_eq!(
        LspMessageReader::new().max_bytes(),
        DEFAULT_MAX_MESSAGE_BYTES
    );
    assert_eq!(
        LspMessageReader::default().max_bytes(),
        DEFAULT_MAX_MESSAGE_BYTES
    );

    let body = serde_json::to_string(&json!({"id": 1, "result": "done"})).unwrap();
    let head = format!("Content-Length: {}\r\n\r\n", body.len());
    let total = head.len() + body.len();

    let mut exact = LspMessageReader::with_max_bytes(total);
    let mut received = Vec::new();
    exact.push(&head, |message| received.push(message)).unwrap();
    exact
        .push(body.as_bytes(), |message| received.push(message))
        .unwrap();
    assert_eq!(received, [json!({"id": 1, "result": "done"})]);

    let mut too_small = LspMessageReader::with_max_bytes(total - 1);
    too_small.push(head.as_bytes(), |_| {}).unwrap();
    let error = too_small.push(body.as_bytes(), |_| {}).unwrap_err();
    assert_eq!(error, LspProtocolError::BufferExceeded);
    assert_eq!(error.to_string(), "LSP message buffer exceeded limit");
}
