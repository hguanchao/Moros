//! 桌面宿主本地状态：最近项目、侧栏/面板宽度与会话置顶（对应 TS `main/store.ts`）。
//!
//! 这些数据属于“哪个窗口打开过什么”，不是 Core 配置；存放在宿主 userData 目录的
//! `desktop-state.json`。文件损坏或字段非法时按字段回退默认值，不阻断启动。

use std::fs;
use std::path::Path;

use serde::{Deserialize, Serialize};
use serde_json::Value;

pub const DEFAULT_SIDEBAR_WIDTH: u32 = 280;
pub const MIN_SIDEBAR_WIDTH: u32 = 200;
pub const MAX_SIDEBAR_WIDTH: u32 = 480;
pub const DEFAULT_PANEL_WIDTH: u32 = 320;
pub const MIN_PANEL_WIDTH: u32 = 260;
pub const MAX_PANEL_WIDTH: u32 = 560;

const MAX_PINNED_SESSIONS: usize = 50;
const MAX_SESSION_ID_LENGTH: usize = 200;

const STATE_FILE_NAME: &str = "desktop-state.json";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RecentProject {
    pub root: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub roots: Option<Vec<String>>,
    pub last_opened_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DesktopState {
    pub recent_projects: Vec<RecentProject>,
    pub pinned_session_ids: Vec<String>,
    pub sidebar_width: u32,
    pub panel_width: u32,
}

impl Default for DesktopState {
    fn default() -> Self {
        Self {
            recent_projects: Vec::new(),
            pinned_session_ids: Vec::new(),
            sidebar_width: DEFAULT_SIDEBAR_WIDTH,
            panel_width: DEFAULT_PANEL_WIDTH,
        }
    }
}

pub struct DesktopStore {
    state: DesktopState,
}

impl DesktopStore {
    /// 打开 userData 下的桌面状态；先清理上次硬退出残留的原子写临时文件，再容错读取。
    pub fn open(user_data_dir: &Path) -> Self {
        cleanup_temp_files(user_data_dir);
        let path = user_data_dir.join(STATE_FILE_NAME);
        let state = fs::read_to_string(&path)
            .ok()
            .and_then(|raw| serde_json::from_str::<Value>(&raw).ok())
            .map(|value| parse_state(&value))
            .unwrap_or_default();
        Self { state }
    }

    pub fn recent_projects(&self) -> &[RecentProject] {
        &self.state.recent_projects
    }

    pub fn pinned_session_ids(&self) -> &[String] {
        &self.state.pinned_session_ids
    }

    pub fn sidebar_width(&self) -> u32 {
        self.state.sidebar_width
    }

    pub fn panel_width(&self) -> u32 {
        self.state.panel_width
    }
}

fn cleanup_temp_files(user_data_dir: &Path) {
    let prefix = format!("{STATE_FILE_NAME}.");
    let Ok(entries) = fs::read_dir(user_data_dir) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if name.starts_with(&prefix) && name.ends_with(".tmp") {
            let _ = fs::remove_file(entry.path());
        }
    }
}

fn parse_state(value: &Value) -> DesktopState {
    let Some(object) = value.as_object() else {
        return DesktopState::default();
    };
    let recent_projects = match object.get("recentProjects") {
        None => Vec::new(),
        Some(value) => match parse_recent_projects(value) {
            Some(projects) => projects,
            // 与原 zod 契约一致：最近项目数组校验失败时整份状态回到默认值。
            None => return DesktopState::default(),
        },
    };
    let pinned_session_ids = match object.get("pinnedSessionIds") {
        None => Vec::new(),
        Some(value) => parse_pinned_session_ids(value).unwrap_or_default(),
    };
    let sidebar_width = parse_width(
        object.get("sidebarWidth"),
        MIN_SIDEBAR_WIDTH,
        MAX_SIDEBAR_WIDTH,
        DEFAULT_SIDEBAR_WIDTH,
    );
    let panel_width = parse_width(
        object.get("panelWidth"),
        MIN_PANEL_WIDTH,
        MAX_PANEL_WIDTH,
        DEFAULT_PANEL_WIDTH,
    );
    DesktopState {
        recent_projects,
        pinned_session_ids,
        sidebar_width,
        panel_width,
    }
}

fn parse_recent_projects(value: &Value) -> Option<Vec<RecentProject>> {
    let items = value.as_array()?;
    let mut projects = Vec::with_capacity(items.len());
    for item in items {
        projects.push(parse_recent_project(item)?);
    }
    Some(projects)
}

fn parse_recent_project(value: &Value) -> Option<RecentProject> {
    let object = value.as_object()?;
    let root = non_empty_string(object.get("root")?)?;
    let name = non_empty_string(object.get("name")?)?;
    let last_opened_at = non_empty_string(object.get("lastOpenedAt")?)?;
    let roots = match object.get("roots") {
        None => None,
        Some(value) => {
            let mut roots = Vec::new();
            for item in value.as_array()? {
                roots.push(non_empty_string(item)?);
            }
            Some(roots)
        }
    };
    Some(RecentProject {
        root,
        name,
        roots,
        last_opened_at,
    })
}

fn parse_pinned_session_ids(value: &Value) -> Option<Vec<String>> {
    let items = value.as_array()?;
    if items.len() > MAX_PINNED_SESSIONS {
        return None;
    }
    let mut ids = Vec::with_capacity(items.len());
    for item in items {
        let id = item.as_str()?;
        if !is_valid_session_id(id) {
            return None;
        }
        ids.push(id.to_owned());
    }
    Some(ids)
}

fn is_valid_session_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= MAX_SESSION_ID_LENGTH
        && id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
}

fn parse_width(value: Option<&Value>, min: u32, max: u32, default: u32) -> u32 {
    value
        .and_then(Value::as_u64)
        .and_then(|width| u32::try_from(width).ok())
        .filter(|width| (min..=max).contains(width))
        .unwrap_or(default)
}

fn non_empty_string(value: &Value) -> Option<String> {
    value
        .as_str()
        .filter(|text| !text.is_empty())
        .map(str::to_owned)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn missing_or_corrupt_state_falls_back_to_defaults() {
        let dir = tempfile::tempdir().unwrap();
        let store = DesktopStore::open(dir.path());
        assert_eq!(store.sidebar_width(), DEFAULT_SIDEBAR_WIDTH);
        assert_eq!(store.panel_width(), DEFAULT_PANEL_WIDTH);
        assert!(store.recent_projects().is_empty());
        assert!(store.pinned_session_ids().is_empty());

        fs::write(dir.path().join(STATE_FILE_NAME), "{not json").unwrap();
        let store = DesktopStore::open(dir.path());
        assert_eq!(store.sidebar_width(), DEFAULT_SIDEBAR_WIDTH);
    }

    #[test]
    fn valid_state_loads_and_invalid_fields_fall_back_independently() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(
            dir.path().join(STATE_FILE_NAME),
            r#"{
                "recentProjects": [
                    { "root": "/work/moros", "name": "moros", "lastOpenedAt": "2026-12-22T00:00:00.000Z" },
                    { "root": "/work/app", "name": "app", "roots": ["/work/app", "/work/app2"], "lastOpenedAt": "2026-12-21T00:00:00.000Z" }
                ],
                "sidebarWidth": 300,
                "panelWidth": 9999,
                "pinnedSessionIds": ["s-1", "bad/id"]
            }"#,
        )
        .unwrap();
        let store = DesktopStore::open(dir.path());
        assert_eq!(store.recent_projects().len(), 2);
        assert_eq!(
            store.recent_projects()[1].roots.as_deref(),
            Some(&["/work/app".to_owned(), "/work/app2".to_owned()][..])
        );
        assert_eq!(store.sidebar_width(), 300);
        assert_eq!(store.panel_width(), DEFAULT_PANEL_WIDTH);
        assert!(store.pinned_session_ids().is_empty());
    }

    #[test]
    fn invalid_recent_projects_reset_whole_state_and_temp_files_are_removed() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(
            dir.path().join(STATE_FILE_NAME),
            r#"{ "recentProjects": [{ "root": "", "name": "x", "lastOpenedAt": "t" }], "sidebarWidth": 300 }"#,
        )
        .unwrap();
        let tmp = dir.path().join("desktop-state.json.abc.tmp");
        fs::write(&tmp, "stale").unwrap();
        let store = DesktopStore::open(dir.path());
        assert_eq!(store.sidebar_width(), DEFAULT_SIDEBAR_WIDTH);
        assert!(!tmp.exists());
    }
}
