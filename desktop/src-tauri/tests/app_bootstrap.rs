use std::sync::mpsc;
use std::time::Duration;

use moros_desktop_lib::events::PUSH_EVENT;
use moros_desktop_lib::state::AppState;
use moros_desktop_lib::{configure, install_state};
use tauri::{Listener, Manager};

#[test]
fn install_state_registers_app_state_and_pushes_events() {
    let mut app = tauri::test::mock_app();
    install_state(&mut app);
    assert!(app.try_state::<AppState>().is_some());

    let (sender, receiver) = mpsc::channel();
    let _ = app.listen(PUSH_EVENT, move |event| {
        let message: serde_json::Value = serde_json::from_str(event.payload()).unwrap();
        let _ = sender.send(message);
    });

    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().to_string_lossy().into_owned();
    let state = app.state::<AppState>();
    state.workspace().set_roots(vec![root.clone()]);
    std::fs::write(temp.path().join("sample.txt"), "sample").unwrap();

    let message = receiver
        .recv_timeout(Duration::from_secs(3))
        .expect("workspace push event");
    assert_eq!(message["type"], "workspace");
    let paths = message["paths"].as_array().unwrap();
    assert!(
        paths.iter().any(|path| path == "sample.txt"),
        "unexpected paths: {paths:?}"
    );

    state.workspace().set_roots(Vec::new());
}

#[test]
fn configure_builds_with_mock_runtime() {
    assert!(
        configure(tauri::test::mock_builder())
            .build(tauri::test::mock_context(tauri::test::noop_assets()))
            .is_ok()
    );
}
