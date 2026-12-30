//! 桌面宿主本地状态：最近项目、侧栏/面板宽度与会话置顶（对应 TS `main/store.ts`）。
//!
//! 这些数据属于“哪个窗口打开过什么”，不是 Core 配置；存放在宿主 userData 目录的
//! `desktop-state.json`。文件损坏或字段非法时按字段回退默认值，不阻断启动。

use std::collections::HashSet;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

pub const DEFAULT_SIDEBAR_WIDTH: u32 = 280;
pub const MIN_SIDEBAR_WIDTH: u32 = 240;
pub const MAX_SIDEBAR_WIDTH: u32 = 360;
pub const DEFAULT_PANEL_WIDTH: u32 = 420;
pub const MIN_PANEL_WIDTH: u32 = 320;
pub const MAX_PANEL_WIDTH: u32 = 720;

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

/// 主窗口上次的普通（非最大化）边界；对应旧 Electron `store.ts` 的 `window` 字段。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WindowBounds {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DesktopState {
    pub recent_projects: Vec<RecentProject>,
    pub window: Option<WindowBounds>,
    pub maximized: bool,
    pub pinned_session_ids: Vec<String>,
    pub sidebar_width: u32,
    pub panel_width: u32,
}

impl Default for DesktopState {
    fn default() -> Self {
        Self {
            recent_projects: Vec::new(),
            window: None,
            maximized: false,
            pinned_session_ids: Vec::new(),
            sidebar_width: DEFAULT_SIDEBAR_WIDTH,
            panel_width: DEFAULT_PANEL_WIDTH,
        }
    }
}

pub struct DesktopStore {
    path: PathBuf,
    state: DesktopState,
    raw_object: Map<String, Value>,
}

impl DesktopStore {
    /// 打开 userData 下的桌面状态；先清理上次硬退出残留的原子写临时文件，再容错读取。
    pub fn open(user_data_dir: &Path) -> Self {
        cleanup_temp_files(user_data_dir);
        let path = user_data_dir.join(STATE_FILE_NAME);
        let parsed = fs::read_to_string(&path)
            .ok()
            .and_then(|raw| serde_json::from_str::<Value>(&raw).ok());
        let (state, raw_object) = match parsed {
            Some(value) => {
                let state = parse_state(&value);
                let raw_object = value.as_object().cloned().unwrap_or_default();
                (state, raw_object)
            }
            None => (DesktopState::default(), Map::new()),
        };
        Self {
            path,
            state,
            raw_object,
        }
    }

    /// 从会话置顶列表移除已删除的会话；有变化才原子落盘，写盘失败时保留内存更新并返回错误。
    pub fn unpin_sessions(&mut self, ids: &[String]) -> Result<(), String> {
        if ids.is_empty() {
            return Ok(());
        }
        let removed: HashSet<&str> = ids.iter().map(String::as_str).collect();
        let pinned_session_ids = self
            .state
            .pinned_session_ids
            .iter()
            .filter(|id| !removed.contains(id.as_str()))
            .cloned()
            .collect::<Vec<_>>();
        if pinned_session_ids.len() == self.state.pinned_session_ids.len() {
            return Ok(());
        }
        self.state.pinned_session_ids = pinned_session_ids;
        self.save()
    }

    /// 设置或取消会话置顶；置顶按最近操作排前、去重并限制上限 50，无变化不写盘。
    pub fn set_pinned(&mut self, id: &str, pinned: bool) -> Result<Vec<String>, String> {
        let mut pinned_session_ids = self
            .state
            .pinned_session_ids
            .iter()
            .filter(|entry| entry.as_str() != id)
            .cloned()
            .collect::<Vec<_>>();
        if pinned {
            pinned_session_ids.insert(0, id.to_owned());
            pinned_session_ids.truncate(MAX_PINNED_SESSIONS);
        }
        if pinned_session_ids != self.state.pinned_session_ids {
            self.state.pinned_session_ids = pinned_session_ids;
            self.save()?;
        }
        Ok(self.state.pinned_session_ids.clone())
    }

    /// 登记或更新最近项目：按规范化根去重并置顶，保留可选附加根，写盘失败返回错误。
    pub fn remember_project(
        &mut self,
        root: &str,
        name: &str,
        roots: Option<&[String]>,
    ) -> Result<(), String> {
        let normalized = normalize_key(root);
        self.state
            .recent_projects
            .retain(|project| normalize_key(&project.root) != normalized);
        self.state.recent_projects.insert(
            0,
            RecentProject {
                root: root.to_owned(),
                name: name.to_owned(),
                roots: roots.map(|items| items.to_vec()),
                last_opened_at: iso8601_now(),
            },
        );
        self.save()
    }

    /// 从最近项目列表移除指定根；不存在时无变化。
    pub fn forget_project(&mut self, root: &str) -> Result<bool, String> {
        let normalized = normalize_key(root);
        let before = self.state.recent_projects.len();
        self.state
            .recent_projects
            .retain(|project| normalize_key(&project.root) != normalized);
        if self.state.recent_projects.len() == before {
            return Ok(false);
        }
        self.save()?;
        Ok(true)
    }

    /// 持久化侧栏宽度：取整并钳制到允许范围，非有限值返回当前宽度，无变化不写盘。
    pub fn set_sidebar_width(&mut self, width: f64) -> Result<u32, String> {
        let Some(clamped) = clamp_width(width, MIN_SIDEBAR_WIDTH, MAX_SIDEBAR_WIDTH) else {
            return Ok(self.state.sidebar_width);
        };
        if clamped == self.state.sidebar_width {
            return Ok(clamped);
        }
        self.state.sidebar_width = clamped;
        self.save()?;
        Ok(clamped)
    }

    /// 持久化右侧面板宽度：取整并钳制到允许范围，非有限值返回当前宽度，无变化不写盘。
    pub fn set_panel_width(&mut self, width: f64) -> Result<u32, String> {
        let Some(clamped) = clamp_width(width, MIN_PANEL_WIDTH, MAX_PANEL_WIDTH) else {
            return Ok(self.state.panel_width);
        };
        if clamped == self.state.panel_width {
            return Ok(clamped);
        }
        self.state.panel_width = clamped;
        self.save()?;
        Ok(clamped)
    }

    /// 持久化主窗口普通边界与最大化状态；边界为空时保留已有记录，无变化不写盘。
    pub fn remember_window(
        &mut self,
        bounds: Option<WindowBounds>,
        maximized: bool,
    ) -> Result<(), String> {
        let mut changed = false;
        if let Some(bounds) = bounds
            && self.state.window.as_ref() != Some(&bounds)
        {
            self.state.window = Some(bounds);
            changed = true;
        }
        if self.state.maximized != maximized {
            self.state.maximized = maximized;
            changed = true;
        }
        if changed {
            self.save()?;
        }
        Ok(())
    }

    fn save(&self) -> Result<(), String> {
        let mut object = self.raw_object.clone();
        match &self.state.window {
            Some(bounds) => {
                object.insert(
                    "window".to_owned(),
                    serde_json::to_value(bounds).map_err(|e| e.to_string())?,
                );
            }
            None => {
                object.remove("window");
            }
        }
        object.insert(
            "maximized".to_owned(),
            serde_json::to_value(self.state.maximized).map_err(|e| e.to_string())?,
        );
        object.insert(
            "recentProjects".to_owned(),
            serde_json::to_value(&self.state.recent_projects).map_err(|e| e.to_string())?,
        );
        object.insert(
            "pinnedSessionIds".to_owned(),
            serde_json::to_value(&self.state.pinned_session_ids).map_err(|e| e.to_string())?,
        );
        object.insert(
            "sidebarWidth".to_owned(),
            serde_json::to_value(self.state.sidebar_width).map_err(|e| e.to_string())?,
        );
        object.insert(
            "panelWidth".to_owned(),
            serde_json::to_value(self.state.panel_width).map_err(|e| e.to_string())?,
        );
        let mut content =
            serde_json::to_string_pretty(&Value::Object(object)).map_err(|e| e.to_string())?;
        content.push('\n');
        atomic_write(&self.path, content.as_bytes())
    }

    pub fn recent_projects(&self) -> &[RecentProject] {
        &self.state.recent_projects
    }

    pub fn window_bounds(&self) -> Option<WindowBounds> {
        self.state.window.clone()
    }

    pub fn window_maximized(&self) -> bool {
        self.state.maximized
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

fn normalize_key(path: &str) -> String {
    let trimmed = path.trim_end_matches(['/', '\\']);
    if cfg!(windows) {
        trimmed.replace('/', "\\").to_ascii_lowercase()
    } else {
        trimmed.to_owned()
    }
}

pub(crate) fn iso8601_now() -> String {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    let seconds = now.as_secs();
    let millis = now.subsec_millis();
    let days = seconds / 86_400;
    let secs = seconds % 86_400;
    let (hours, minutes, second) = (secs / 3_600, (secs % 3_600) / 60, secs % 60);
    // 公历日期换算（Howard Hinnant civil_from_days）。
    let z = days as i64 + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let year = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if month <= 2 { year + 1 } else { year };
    format!("{year:04}-{month:02}-{day:02}T{hours:02}:{minutes:02}:{second:02}.{millis:03}Z")
}

fn atomic_write(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    let file_name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or(STATE_FILE_NAME);
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let temp_path = parent.join(format!("{file_name}.{}.{nonce}.tmp", std::process::id()));
    let result = (|| -> std::io::Result<()> {
        fs::create_dir_all(parent)?;
        let mut file = fs::File::create(&temp_path)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
        fs::rename(&temp_path, path)
    })();
    if let Err(error) = result {
        let _ = fs::remove_file(&temp_path);
        return Err(error.to_string());
    }
    Ok(())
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
    let window = object.get("window").and_then(parse_window_bounds);
    let maximized = object
        .get("maximized")
        .and_then(Value::as_bool)
        .unwrap_or(false);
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
        window,
        maximized,
        pinned_session_ids,
        sidebar_width,
        panel_width,
    }
}

fn parse_window_bounds(value: &Value) -> Option<WindowBounds> {
    let object = value.as_object()?;
    let x = i32::try_from(object.get("x")?.as_i64()?).ok()?;
    let y = i32::try_from(object.get("y")?.as_i64()?).ok()?;
    let width = u32::try_from(object.get("width")?.as_i64()?).ok()?;
    let height = u32::try_from(object.get("height")?.as_i64()?).ok()?;
    if width == 0 || height == 0 {
        return None;
    }
    Some(WindowBounds {
        x,
        y,
        width,
        height,
    })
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

fn clamp_width(width: f64, min: u32, max: u32) -> Option<u32> {
    width
        .is_finite()
        .then(|| width.round().clamp(min as f64, max as f64) as u32)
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
    fn save_creates_missing_user_data_directory() {
        let dir = tempfile::tempdir().unwrap();
        let user_data = dir.path().join("com.moros.harness");
        assert!(!user_data.exists());

        let mut store = DesktopStore::open(&user_data);
        store
            .remember_project("E:\\Projects\\AntX", "AntX", None)
            .unwrap();
        assert!(user_data.join(STATE_FILE_NAME).exists());
        let reopened = DesktopStore::open(&user_data);
        assert_eq!(reopened.recent_projects().len(), 1);
        assert_eq!(reopened.recent_projects()[0].root, "E:\\Projects\\AntX");
    }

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

    #[test]
    fn unpin_sessions_persists_and_preserves_unknown_fields() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(STATE_FILE_NAME);
        fs::write(
            &path,
            r#"{
                "recentProjects": [
                    { "root": "/work/moros", "name": "moros", "lastOpenedAt": "2026-12-22T00:00:00.000Z" }
                ],
                "window": { "x": 10, "y": 20, "width": 1280, "height": 820 },
                "maximized": true,
                "pinnedSessionIds": ["s-1", "s-2", "s-3"],
                "sidebarWidth": 300,
                "panelWidth": 420
            }"#,
        )
        .unwrap();

        let mut store = DesktopStore::open(dir.path());
        store
            .unpin_sessions(&["s-2".to_owned(), "missing".to_owned()])
            .unwrap();
        assert_eq!(
            store
                .pinned_session_ids()
                .iter()
                .map(String::as_str)
                .collect::<Vec<_>>(),
            vec!["s-1", "s-3"]
        );

        let raw: Value = serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(raw["pinnedSessionIds"], serde_json::json!(["s-1", "s-3"]));
        assert_eq!(raw["window"]["width"], 1280);
        assert_eq!(raw["maximized"], true);
        assert_eq!(raw["sidebarWidth"], 300);
        assert_eq!(
            fs::read_dir(dir.path())
                .unwrap()
                .filter_map(Result::ok)
                .filter(|entry| entry.file_name().to_string_lossy().ends_with(".tmp"))
                .count(),
            0
        );

        let reopened = DesktopStore::open(dir.path());
        assert_eq!(
            reopened
                .pinned_session_ids()
                .iter()
                .map(String::as_str)
                .collect::<Vec<_>>(),
            vec!["s-1", "s-3"]
        );
        assert_eq!(reopened.sidebar_width(), 300);

        let before = fs::read_to_string(&path).unwrap();
        let mut reopened = reopened;
        reopened.unpin_sessions(&["missing".to_owned()]).unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), before);
    }

    #[test]
    fn set_pinned_orders_dedupes_caps_and_persists() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(STATE_FILE_NAME);
        fs::write(
            &path,
            r#"{ "window": { "x": 1, "y": 2, "width": 800, "height": 600 } }"#,
        )
        .unwrap();

        let mut store = DesktopStore::open(dir.path());
        assert_eq!(store.set_pinned("alpha", true).unwrap(), vec!["alpha"]);
        assert_eq!(
            store.set_pinned("beta", true).unwrap(),
            vec!["beta", "alpha"]
        );
        assert_eq!(
            store.set_pinned("alpha", true).unwrap(),
            vec!["alpha", "beta"]
        );
        assert_eq!(
            store.set_pinned("missing", false).unwrap(),
            vec!["alpha", "beta"]
        );
        assert_eq!(store.set_pinned("beta", false).unwrap(), vec!["alpha"]);

        let raw: Value = serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(raw["pinnedSessionIds"], serde_json::json!(["alpha"]));
        assert_eq!(raw["window"]["width"], 800);

        for index in 0..55 {
            store.set_pinned(&format!("cap-{index}"), true).unwrap();
        }
        let pinned = store.pinned_session_ids().to_vec();
        assert_eq!(pinned.len(), MAX_PINNED_SESSIONS);
        assert_eq!(pinned.first().map(String::as_str), Some("cap-54"));
        assert_eq!(pinned.last().map(String::as_str), Some("cap-5"));

        let reopened = DesktopStore::open(dir.path());
        assert_eq!(reopened.pinned_session_ids(), pinned.as_slice());
    }

    #[test]
    fn set_sidebar_width_rounds_clamps_and_persists_only_on_change() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(STATE_FILE_NAME);
        fs::write(
            &path,
            r#"{ "window": { "x": 1, "y": 2, "width": 800, "height": 600 }, "sidebarWidth": 300, "panelWidth": 420 }"#,
        )
        .unwrap();

        let mut store = DesktopStore::open(dir.path());
        assert_eq!(store.set_sidebar_width(f64::NAN).unwrap(), 300);
        assert_eq!(store.set_sidebar_width(f64::INFINITY).unwrap(), 300);

        let before = fs::read_to_string(&path).unwrap();
        assert_eq!(store.set_sidebar_width(300.4).unwrap(), 300);
        assert_eq!(store.set_sidebar_width(300.0).unwrap(), 300);
        assert_eq!(fs::read_to_string(&path).unwrap(), before);

        assert_eq!(store.set_sidebar_width(333.6).unwrap(), 334);
        let raw: Value = serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(raw["sidebarWidth"], 334);
        assert_eq!(raw["panelWidth"], 420);
        assert_eq!(raw["window"]["width"], 800);

        assert_eq!(store.set_sidebar_width(-5.0).unwrap(), MIN_SIDEBAR_WIDTH);
        assert_eq!(store.set_sidebar_width(9999.0).unwrap(), MAX_SIDEBAR_WIDTH);
        let reopened = DesktopStore::open(dir.path());
        assert_eq!(reopened.sidebar_width(), MAX_SIDEBAR_WIDTH);
        assert_eq!(reopened.panel_width(), 420);
    }

    #[test]
    fn set_panel_width_rounds_clamps_and_persists_only_on_change() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(STATE_FILE_NAME);
        fs::write(
            &path,
            r#"{ "window": { "x": 1, "y": 2, "width": 800, "height": 600 }, "sidebarWidth": 300, "panelWidth": 420 }"#,
        )
        .unwrap();

        let mut store = DesktopStore::open(dir.path());
        assert_eq!(store.set_panel_width(f64::NAN).unwrap(), 420);
        assert_eq!(store.set_panel_width(f64::INFINITY).unwrap(), 420);

        let before = fs::read_to_string(&path).unwrap();
        assert_eq!(store.set_panel_width(420.4).unwrap(), 420);
        assert_eq!(fs::read_to_string(&path).unwrap(), before);

        assert_eq!(store.set_panel_width(455.6).unwrap(), 456);
        let raw: Value = serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(raw["panelWidth"], 456);
        assert_eq!(raw["sidebarWidth"], 300);
        assert_eq!(raw["window"]["width"], 800);

        assert_eq!(store.set_panel_width(-5.0).unwrap(), MIN_PANEL_WIDTH);
        assert_eq!(store.set_panel_width(9999.0).unwrap(), MAX_PANEL_WIDTH);
        let reopened = DesktopStore::open(dir.path());
        assert_eq!(reopened.panel_width(), MAX_PANEL_WIDTH);
        assert_eq!(reopened.sidebar_width(), 300);
    }

    #[test]
    fn remember_window_persists_bounds_and_maximized_and_drops_invalid_bounds() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(STATE_FILE_NAME);
        let mut store = DesktopStore::open(dir.path());
        assert_eq!(store.window_bounds(), None);
        assert!(!store.window_maximized());

        let bounds = WindowBounds {
            x: -40,
            y: 16,
            width: 1440,
            height: 900,
        };
        store.remember_window(Some(bounds.clone()), true).unwrap();
        let raw: Value = serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(raw["window"]["x"], -40);
        assert_eq!(raw["window"]["height"], 900);
        assert_eq!(raw["maximized"], true);
        let reopened = DesktopStore::open(dir.path());
        assert_eq!(reopened.window_bounds(), Some(bounds.clone()));
        assert!(reopened.window_maximized());

        let before = fs::read_to_string(&path).unwrap();
        store.remember_window(None, true).unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), before);

        fs::write(
            &path,
            r#"{ "window": { "x": 1, "y": 2, "width": 0, "height": 600 }, "maximized": "yes" }"#,
        )
        .unwrap();
        let mut store = DesktopStore::open(dir.path());
        assert_eq!(store.window_bounds(), None);
        assert!(!store.window_maximized());
        store.remember_window(None, true).unwrap();
        let raw: Value = serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
        assert!(raw.get("window").is_none());
        assert_eq!(raw["maximized"], true);
    }
}
