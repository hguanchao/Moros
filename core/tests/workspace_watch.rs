use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

use moros_core::workspace::{WorkspaceWatchOptions, watch_workspace};

fn wait_for_batch(
    receiver: &mpsc::Receiver<Vec<String>>,
    timeout: Duration,
) -> Option<Vec<String>> {
    receiver.recv_timeout(timeout).ok()
}

#[test]
fn watch_workspace_debounces_ignores_and_closes() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    std::fs::create_dir(root.join(".git")).unwrap();
    let (sender, receiver) = mpsc::channel();
    let sender = Arc::new(Mutex::new(sender));
    let listener = move |paths: Vec<String>| {
        let _ = sender.lock().unwrap().send(paths);
    };
    let watch = watch_workspace(
        &[root],
        listener,
        WorkspaceWatchOptions {
            debounce_ms: Some(60),
            on_error: None,
        },
    );

    std::fs::write(root.join(".git/ignored.txt"), "ignored").unwrap();
    std::fs::write(root.join("note.txt"), "first").unwrap();
    std::fs::write(root.join("note.txt"), "second").unwrap();

    let batch = wait_for_batch(&receiver, Duration::from_secs(3)).expect("watch batch");
    assert!(
        batch.iter().any(|path| path == "note.txt"),
        "unexpected batch: {batch:?}"
    );
    assert!(
        !batch
            .iter()
            .any(|path| path.split('/').any(|segment| segment == ".git")),
        "ignored path leaked: {batch:?}"
    );

    std::fs::write(root.join("note.txt"), "third").unwrap();
    let next = wait_for_batch(&receiver, Duration::from_secs(3)).expect("second watch batch");
    assert!(
        next.iter().any(|path| path == "note.txt"),
        "unexpected second batch: {next:?}"
    );

    watch.close();
    watch.close();
    std::thread::sleep(Duration::from_millis(100));
    std::fs::write(root.join("after-close.txt"), "done").unwrap();
    let deadline = Instant::now() + Duration::from_millis(250);
    while Instant::now() < deadline {
        if let Ok(batch) = receiver.recv_timeout(Duration::from_millis(50)) {
            assert!(
                !batch.iter().any(|path| path == "after-close.txt"),
                "event delivered after close: {batch:?}"
            );
        }
    }
}

#[test]
fn watch_workspace_reports_initialization_error_and_returns_noop_handle() {
    let temp = tempfile::tempdir().unwrap();
    let missing = temp.path().join("missing");
    let errors = Arc::new(Mutex::new(Vec::<String>::new()));
    let captured = Arc::clone(&errors);
    let on_error = Arc::new(move |message: String| {
        captured.lock().unwrap().push(message);
    });
    let watch = watch_workspace(
        &[missing],
        |_| {},
        WorkspaceWatchOptions {
            debounce_ms: Some(20),
            on_error: Some(on_error),
        },
    );
    assert_eq!(errors.lock().unwrap().len(), 1);
    watch.close();
    watch.close();
}
