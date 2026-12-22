use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use moros_desktop_lib::commands::register_commands;
use moros_desktop_lib::events::PushMessage;
use moros_desktop_lib::host::workspace::WorkspaceHost;
use moros_desktop_lib::state::AppState;

fn root_string(path: &std::path::Path) -> String {
    path.to_string_lossy().into_owned()
}

fn recv_workspace_paths(
    receiver: &mpsc::Receiver<PushMessage>,
    timeout: Duration,
) -> Option<Vec<String>> {
    receiver
        .recv_timeout(timeout)
        .ok()
        .and_then(|message| match message {
            PushMessage::Workspace { paths } => Some(paths),
            _ => None,
        })
}

#[tokio::test]
async fn workspace_host_lists_reads_text_and_binary() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    std::fs::create_dir(root.join("src")).unwrap();
    std::fs::write(root.join("src/main.rs"), "fn main() {}\n").unwrap();
    std::fs::write(root.join(".hidden"), "secret").unwrap();
    let png = vec![0x89, b'P', b'N', b'G', 0, 1, 2, 3];
    std::fs::write(root.join("image.png"), &png).unwrap();

    let host = WorkspaceHost::new(Arc::new(|_: PushMessage| {}));
    host.set_roots(vec![root_string(root)]);

    let entries = host.list("", Some(false)).await.unwrap();
    let names: Vec<&str> = entries.iter().map(|entry| entry.name.as_str()).collect();
    assert_eq!(names, ["src", "image.png"]);

    let text = host.read_text("src/main.rs").await.unwrap();
    assert_eq!(text.path, "src/main.rs");
    assert_eq!(text.text.as_deref(), Some("fn main() {}\n"));
    assert!(!text.binary);
    assert!(!text.truncated);

    let binary = host.read_binary("image.png").await.unwrap();
    assert_eq!(binary.path, "image.png");
    assert_eq!(binary.bytes, png.len() as u64);
    assert_eq!(binary.mime, "image/png");
    assert!(!binary.truncated);
    let encoded = binary
        .data_url
        .strip_prefix("data:image/png;base64,")
        .unwrap();
    assert_eq!(STANDARD.decode(encoded).unwrap(), png);

    let large_bytes = (2 * 1024 * 1024) + 5;
    std::fs::write(root.join("large.bin"), vec![7u8; large_bytes]).unwrap();
    let large = host.read_binary("large.bin").await.unwrap();
    assert_eq!(large.path, "large.bin");
    assert_eq!(large.bytes, large_bytes as u64);
    assert_eq!(large.mime, "application/octet-stream");
    assert!(large.truncated);
    let decoded = large
        .data_url
        .strip_prefix("data:application/octet-stream;base64,")
        .unwrap();
    assert_eq!(STANDARD.decode(decoded).unwrap().len(), 2 * 1024 * 1024);

    host.set_roots(Vec::new());
}

#[tokio::test]
async fn workspace_host_validates_paths_and_maps_errors() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    std::fs::write(root.join("note.txt"), "hello").unwrap();

    let host = WorkspaceHost::new(Arc::new(|_: PushMessage| {}));
    host.set_roots(vec![root_string(root)]);

    let too_long = "a".repeat(4097);
    for error in [
        host.read_text("").await.unwrap_err(),
        host.read_text(&too_long).await.unwrap_err(),
        host.read_binary("").await.unwrap_err(),
        host.read_binary(&too_long).await.unwrap_err(),
        host.list(&too_long, None).await.unwrap_err(),
    ] {
        assert_eq!(error.code.as_deref(), Some("invalid-request"));
        assert!(!error.message.is_empty());
    }

    assert!(host.list("", None).await.unwrap().len() == 1);

    let escaped = host.read_text("../outside.txt").await.unwrap_err();
    assert_eq!(escaped.code, None);
    assert!(!escaped.message.is_empty());

    let missing = host.read_binary("missing.png").await.unwrap_err();
    assert_eq!(missing.code, None);
    assert!(!missing.message.is_empty());

    host.set_roots(Vec::new());
}

#[test]
fn workspace_commands_are_registered_and_return_contract_shapes() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    std::fs::write(root.join("hello.txt"), "hi").unwrap();

    let state = AppState::new(Arc::new(|_: PushMessage| {}));
    state.workspace().set_roots(vec![root_string(root)]);
    let app = register_commands(tauri::test::mock_builder())
        .manage(state)
        .build(tauri::test::mock_context(tauri::test::noop_assets()))
        .unwrap();
    let webview = tauri::WebviewWindowBuilder::new(&app, "main", Default::default())
        .build()
        .unwrap();

    let invoke = |cmd: &str, body: serde_json::Value| {
        tauri::test::get_ipc_response(
            &webview,
            tauri::webview::InvokeRequest {
                cmd: cmd.to_owned(),
                callback: tauri::ipc::CallbackFn(0),
                error: tauri::ipc::CallbackFn(1),
                url: if cfg!(any(windows, target_os = "android")) {
                    "http://tauri.localhost"
                } else {
                    "tauri://localhost"
                }
                .parse()
                .unwrap(),
                body: tauri::ipc::InvokeBody::Json(body),
                headers: Default::default(),
                invoke_key: tauri::test::INVOKE_KEY.to_owned(),
            },
        )
    };

    let list = invoke(
        "workspace_list",
        serde_json::json!({ "path": "", "includeHidden": false }),
    )
    .unwrap()
    .deserialize::<serde_json::Value>()
    .unwrap();
    assert_eq!(list[0]["name"], "hello.txt");
    assert_eq!(list[0]["kind"], "file");

    let text = invoke("workspace_read", serde_json::json!({ "path": "hello.txt" }))
        .unwrap()
        .deserialize::<serde_json::Value>()
        .unwrap();
    assert_eq!(text["path"], "hello.txt");
    assert_eq!(text["text"], "hi");
    assert_eq!(text["binary"], false);

    let error = invoke("workspace_read", serde_json::json!({ "path": "" })).unwrap_err();
    assert_eq!(error["code"], "invalid-request");
    assert!(
        error["message"]
            .as_str()
            .is_some_and(|message| !message.is_empty())
    );
}

#[test]
fn replacing_roots_rebinds_watcher_and_pushes_workspace_events() {
    let first = tempfile::tempdir().unwrap();
    let second = tempfile::tempdir().unwrap();
    let (sender, receiver) = mpsc::channel();
    let sender = Arc::new(Mutex::new(sender));
    let push = Arc::new(move |message: PushMessage| {
        if let Ok(sender) = sender.lock() {
            let _ = sender.send(message);
        }
    });
    let host = WorkspaceHost::new(push);

    host.set_roots(vec![root_string(first.path())]);
    std::fs::write(first.path().join("first.txt"), "first").unwrap();
    let batch = recv_workspace_paths(&receiver, Duration::from_secs(3))
        .expect("first workspace watch batch");
    assert!(
        batch.iter().any(|path| path == "first.txt"),
        "unexpected batch: {batch:?}"
    );

    host.set_roots(vec![root_string(second.path())]);
    std::thread::sleep(Duration::from_millis(100));
    while receiver.try_recv().is_ok() {}

    std::fs::write(first.path().join("after-switch.txt"), "old").unwrap();
    std::thread::sleep(Duration::from_millis(300));
    assert!(
        receiver.try_recv().is_err(),
        "old root should not push after watcher replacement"
    );

    std::fs::write(second.path().join("second.txt"), "second").unwrap();
    let batch = recv_workspace_paths(&receiver, Duration::from_secs(3))
        .expect("second workspace watch batch");
    assert!(
        batch.iter().any(|path| path == "second.txt"),
        "unexpected batch: {batch:?}"
    );

    host.set_roots(Vec::new());
}
