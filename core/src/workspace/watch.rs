//! 工作区递归文件监听（对齐 TS `packages/core/src/workspace/watch.ts`，底层改用 `notify`）。

use std::collections::HashSet;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::thread;
use std::time::{Duration, Instant};

use notify::{Event, RecommendedWatcher, RecursiveMode, Watcher};

use crate::harness::path_sandbox::{PathPlatform, qualify_workspace_path};
use crate::workspace::files::is_ignored_workspace_path;

/// 合并窗口：文件保存常触发多次事件，120ms 足够合并成一次刷新。
pub const DEFAULT_DEBOUNCE_MS: u64 = 120;

/// 单批最多上报的路径数，防止依赖目录爆发时淹没消息通道。
pub const MAX_BATCH: usize = 500;

pub type WorkspaceWatchErrorCallback = Arc<dyn Fn(String) + Send + Sync>;

#[derive(Clone, Default)]
pub struct WorkspaceWatchOptions {
    pub debounce_ms: Option<u64>,
    pub on_error: Option<WorkspaceWatchErrorCallback>,
}

enum WatchMessage {
    Event {
        root: String,
        event: notify::Result<Event>,
    },
    Close,
}

/// 可关闭的监听句柄；`close` 幂等，句柄释放时也会停止监听。
pub struct WorkspaceWatch {
    closed: Arc<AtomicBool>,
    close_tx: Option<Sender<WatchMessage>>,
}

impl WorkspaceWatch {
    fn noop() -> Self {
        Self {
            closed: Arc::new(AtomicBool::new(true)),
            close_tx: None,
        }
    }

    /// 停止监听；可重复调用。
    pub fn close(&self) {
        if let Some(sender) = &self.close_tx
            && !self.closed.swap(true, Ordering::SeqCst)
        {
            let _ = sender.send(WatchMessage::Close);
        }
    }
}

impl Drop for WorkspaceWatch {
    fn drop(&mut self) {
        self.close();
    }
}

/// 监听工作区内文件变化，按防抖窗口合并成一批相对路径。
pub fn watch_workspace<P, F>(
    project_roots: &[P],
    listener: F,
    options: WorkspaceWatchOptions,
) -> WorkspaceWatch
where
    P: AsRef<Path>,
    F: Fn(Vec<String>) + Send + Sync + 'static,
{
    let roots: Vec<String> = project_roots
        .iter()
        .map(|root| root.as_ref().to_string_lossy().into_owned())
        .collect();
    if roots.is_empty() {
        return WorkspaceWatch::noop();
    }
    let (sender, receiver) = mpsc::channel();
    let mut watchers: Vec<RecommendedWatcher> = Vec::with_capacity(roots.len());
    let mut init_error: Option<String> = None;
    for root in &roots {
        let callback_root = root.clone();
        let callback_sender = sender.clone();
        let watcher = notify::recommended_watcher(move |event| {
            let _ = callback_sender.send(WatchMessage::Event {
                root: callback_root.clone(),
                event,
            });
        });
        match watcher {
            Ok(mut watcher) => match watcher.watch(Path::new(root), RecursiveMode::Recursive) {
                Ok(()) => watchers.push(watcher),
                Err(error) => {
                    init_error = Some(error.to_string());
                    break;
                }
            },
            Err(error) => {
                init_error = Some(error.to_string());
                break;
            }
        }
    }
    if let Some(error) = init_error {
        drop(watchers);
        if let Some(callback) = &options.on_error {
            callback(error);
        }
        return WorkspaceWatch::noop();
    }
    let closed = Arc::new(AtomicBool::new(false));
    let thread_closed = Arc::clone(&closed);
    let debounce = Duration::from_millis(options.debounce_ms.unwrap_or(DEFAULT_DEBOUNCE_MS));
    let on_error = options.on_error.clone();
    let spawned = thread::Builder::new()
        .name("moros-workspace-watch".to_owned())
        .spawn(move || {
            run_watch_loop(
                roots,
                receiver,
                watchers,
                listener,
                debounce,
                on_error,
                thread_closed,
            );
        });
    if let Err(error) = spawned {
        closed.store(true, Ordering::SeqCst);
        if let Some(callback) = &options.on_error {
            callback(error.to_string());
        }
        return WorkspaceWatch::noop();
    }
    WorkspaceWatch {
        closed,
        close_tx: Some(sender),
    }
}

fn run_watch_loop<F>(
    roots: Vec<String>,
    receiver: Receiver<WatchMessage>,
    _watchers: Vec<RecommendedWatcher>,
    listener: F,
    debounce: Duration,
    on_error: Option<WorkspaceWatchErrorCallback>,
    closed: Arc<AtomicBool>,
) where
    F: Fn(Vec<String>),
{
    let platform = PathPlatform::host();
    let mut pending = PendingPaths::default();
    let mut deadline: Option<Instant> = None;
    loop {
        if closed.load(Ordering::SeqCst) {
            break;
        }
        let message = match deadline {
            Some(limit) => {
                let remaining = limit.saturating_duration_since(Instant::now());
                match receiver.recv_timeout(remaining) {
                    Ok(message) => Some(message),
                    Err(RecvTimeoutError::Timeout) => None,
                    Err(RecvTimeoutError::Disconnected) => break,
                }
            }
            None => match receiver.recv() {
                Ok(message) => Some(message),
                Err(_) => break,
            },
        };
        if closed.load(Ordering::SeqCst) {
            break;
        }
        if let Some(message) = message {
            match message {
                WatchMessage::Close => break,
                WatchMessage::Event { root, event } => match event {
                    Ok(event) => {
                        let mut added = false;
                        if event.paths.is_empty() {
                            if let Ok(path) = qualify_workspace_path(&roots, &root, platform) {
                                added |= pending.insert(path);
                            }
                        } else {
                            for path in &event.paths {
                                let absolute = path.to_string_lossy();
                                let Ok(qualified) =
                                    qualify_workspace_path(&roots, &absolute, platform)
                                else {
                                    continue;
                                };
                                if is_ignored_workspace_path(&qualified) {
                                    continue;
                                }
                                added |= pending.insert(qualified);
                            }
                        }
                        if added && deadline.is_none() {
                            deadline = Some(Instant::now() + debounce);
                        }
                    }
                    Err(error) => {
                        if let Some(callback) = &on_error {
                            callback(error.to_string());
                        }
                    }
                },
            }
        }
        if let Some(limit) = deadline
            && !closed.load(Ordering::SeqCst)
            && Instant::now() >= limit
        {
            deadline = None;
            let batch = pending.take_batch(MAX_BATCH);
            if !batch.is_empty() {
                listener(batch);
            }
        }
    }
}

#[derive(Default)]
struct PendingPaths {
    seen: HashSet<String>,
    order: Vec<String>,
}

impl PendingPaths {
    fn insert(&mut self, path: String) -> bool {
        if self.seen.insert(path.clone()) {
            self.order.push(path);
            true
        } else {
            false
        }
    }

    fn take_batch(&mut self, max: usize) -> Vec<String> {
        let mut all = std::mem::take(&mut self.order);
        self.seen.clear();
        all.truncate(max);
        all
    }
}

#[cfg(test)]
mod tests {
    use super::PendingPaths;

    #[test]
    fn pending_paths_keeps_first_order_and_caps_batch() {
        let mut pending = PendingPaths::default();
        assert!(pending.insert("a".to_owned()));
        assert!(!pending.insert("a".to_owned()));
        assert!(pending.insert("b".to_owned()));
        assert!(pending.insert("c".to_owned()));
        assert_eq!(pending.take_batch(2), vec!["a".to_owned(), "b".to_owned()]);
        assert!(pending.take_batch(2).is_empty());
        assert!(pending.insert("a".to_owned()));
    }
}
