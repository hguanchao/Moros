//! 工作区登记、Git 只读查询/分支切换与系统集成（文件管理器、终端、剪贴板、外部链接）。

use std::collections::HashSet;
use std::path::{Component, Path, PathBuf};
use std::process::Command;

use serde_json::{Value, json};

use moros_core::diff::line_diff::{DiffOptions, decode_diff_text, diff_lines};
use moros_core::services::session::{ModelCatalog, SessionListPageOptions};
use moros_core::session::normalize_project_root;
use moros_core::workspace::assert_workspace_root;

use crate::error::RpcError;
use crate::host::app::{AppHost, ProjectSnapshot, WorkspaceTarget};
use crate::host::store::RecentProject;

const MAX_WORKSPACE_ROOTS: usize = 16;
const MAX_PROJECT_NAME_LENGTH: usize = 255;
const GIT_DIFF_MAX_BYTES: usize = 1024 * 1024;

fn same_roots(left: &[String], right: &[String]) -> bool {
    left.len() == right.len()
        && left
            .iter()
            .zip(right)
            .all(|(a, b)| same_root(Path::new(a), Path::new(b)))
}

fn same_root(left: &Path, right: &Path) -> bool {
    normalize_project_root(left) == normalize_project_root(right)
}

fn workspace_error(code: &str, message: &str) -> RpcError {
    RpcError::coded(code, message)
}

pub fn validate_project_name(name: &str) -> Result<(), RpcError> {
    let invalid_chars = name.chars().any(|c| {
        matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*') || c.is_control()
    });
    let trimmed = name.trim_end_matches(['.', ' ']);
    let reserved = {
        let lower = name.to_ascii_lowercase();
        let head = lower.split('.').next().unwrap_or("");
        matches!(
            head,
            "con"
                | "prn"
                | "aux"
                | "nul"
                | "conin$"
                | "conout$"
                | "com1"
                | "com2"
                | "com3"
                | "com4"
                | "com5"
                | "com6"
                | "com7"
                | "com8"
                | "com9"
                | "lpt1"
                | "lpt2"
                | "lpt3"
                | "lpt4"
                | "lpt5"
                | "lpt6"
                | "lpt7"
                | "lpt8"
                | "lpt9"
        )
    };
    if name.is_empty()
        || name.len() > MAX_PROJECT_NAME_LENGTH
        || name == "."
        || name.contains("..")
        || invalid_chars
        || trimmed.len() != name.len()
        || reserved
    {
        return Err(workspace_error(
            "invalid-project-name",
            "Choose a valid project folder name",
        ));
    }
    Ok(())
}

impl AppHost {
    /// 校验单目录为普通项目根（canonical 且不能是任务根）。
    pub async fn assert_project_directory(&self, input: &str) -> Result<String, RpcError> {
        let root = assert_workspace_root(input).await.map_err(|_| {
            workspace_error("invalid-project", "The project folder is not accessible")
        })?;
        if same_root(Path::new(&root), Path::new(&self.task_root)) {
            return Err(workspace_error(
                "invalid-project",
                "The tasks workspace cannot be selected as a project",
            ));
        }
        Ok(root)
    }

    async fn assert_workspace_roots(
        &self,
        inputs: &[String],
        primary: Option<&str>,
    ) -> Result<Vec<String>, RpcError> {
        if inputs.is_empty() || inputs.len() > MAX_WORKSPACE_ROOTS {
            return Err(workspace_error(
                "invalid-project",
                "Choose between 1 and 16 workspace folders",
            ));
        }
        let mut seen = HashSet::new();
        let mut roots = Vec::new();
        for input in inputs {
            let root = self.assert_project_directory(input).await?;
            if seen.insert(normalize_project_root(Path::new(&root))) {
                roots.push(root);
            }
        }
        if let Some(primary) = primary {
            let key = normalize_project_root(Path::new(primary));
            let Some(index) = roots
                .iter()
                .position(|root| normalize_project_root(Path::new(root)) == key)
            else {
                return Err(workspace_error(
                    "invalid-project",
                    "The primary workspace folder is missing",
                ));
            };
            let primary_root = roots.remove(index);
            roots.insert(0, primary_root);
        }
        Ok(roots)
    }

    pub(crate) async fn resolve_workspace(
        &self,
        target: &WorkspaceTarget,
    ) -> Result<(String, Vec<String>), RpcError> {
        match target {
            WorkspaceTarget::Tasks => {
                let root = assert_workspace_root(&self.task_root).await.map_err(|_| {
                    workspace_error(
                        "task-workspace-error",
                        "The default tasks workspace is not accessible",
                    )
                })?;
                if !same_root(Path::new(&root), Path::new(&self.task_root)) {
                    return Err(workspace_error(
                        "task-workspace-error",
                        "The tasks workspace directory changed",
                    ));
                }
                Ok((root.clone(), vec![root]))
            }
            WorkspaceTarget::Project { root, roots } => {
                let primary = self.assert_project_directory(root).await?;
                let all = match roots {
                    Some(items) if !items.is_empty() => {
                        self.assert_workspace_roots(items, Some(&primary)).await?
                    }
                    _ => vec![primary.clone()],
                };
                Ok((primary, all))
            }
        }
    }

    pub(crate) async fn switch_workspace(&self, root: String, roots: Vec<String>) {
        let previous_root = {
            let mut state = self.workspace.lock().await;
            let same_primary = state
                .project_root
                .as_deref()
                .is_some_and(|current| same_root(Path::new(current), Path::new(&root)));
            let same_scope = same_roots(&state.roots, &roots);
            if same_primary && same_scope {
                return;
            }
            let previous_root = state.project_root.clone();
            state.project_root = Some(root.clone());
            state.roots = roots.clone();
            state.current_session = None;
            previous_root
        };
        if let Some(previous_root) = previous_root {
            self.release_idle_leases_in_root(&previous_root).await;
        }
        self.workspace_host.set_roots(roots.clone());
        let root_paths: Vec<PathBuf> = roots.iter().map(PathBuf::from).collect();
        self.service.prepare_mcp(&root, Some(&root_paths)).await;
    }

    async fn release_idle_leases_in_root(&self, root: &str) {
        let mut cursor = None;
        loop {
            let page = self
                .service
                .list_sessions_page(
                    Path::new(root),
                    SessionListPageOptions {
                        cursor,
                        limit: Some(100),
                        query: None,
                        include_archived: true,
                    },
                )
                .await;
            for meta in &page.items {
                if self.chat.is_running(&meta.id) || self.chat.queued_count(&meta.id) > 0 {
                    continue;
                }
                if self.service.has_session_lease(&meta.id) {
                    self.service.release_session_lease(&meta.id).await;
                }
            }
            match page.next_cursor {
                Some(next) => cursor = Some(next),
                None => break,
            }
        }
    }

    pub(crate) async fn remember_project(&self, root: &str, roots: &[String]) {
        if same_root(Path::new(root), Path::new(&self.task_root)) {
            return;
        }
        let name = Path::new(root)
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .filter(|name| !name.is_empty())
            .unwrap_or_else(|| root.to_owned());
        let extra = if roots.len() > 1 {
            Some(roots.to_vec())
        } else {
            None
        };
        let _ = self
            .lock_store()
            .remember_project(root, &name, extra.as_deref());
    }

    async fn read_trust(
        &self,
        root: &str,
        roots: &[String],
    ) -> crate::host::app::WorkspaceTrustView {
        let root_paths: Vec<PathBuf> = roots.iter().map(PathBuf::from).collect();
        let status = self
            .service
            .get_workspace_trust(Path::new(root), Some(&root_paths))
            .await;
        match status {
            Ok(status) => crate::host::app::WorkspaceTrustView {
                required: status.required,
                decision: status.decision,
                files: status
                    .files
                    .iter()
                    .map(|p| p.to_string_lossy().into_owned())
                    .collect(),
                skill_directories: status
                    .skill_directories
                    .iter()
                    .map(|p| p.to_string_lossy().into_owned())
                    .collect(),
            },
            Err(_) => crate::host::app::WorkspaceTrustView {
                required: true,
                decision: None,
                files: Vec::new(),
                skill_directories: Vec::new(),
            },
        }
    }

    /// 组装当前工作区的完整快照；不自动创建会话。
    pub async fn project_snapshot(&self) -> Result<ProjectSnapshot, RpcError> {
        let state = self.workspace.lock().await.clone();
        let root = state
            .project_root
            .clone()
            .unwrap_or_else(|| self.task_root.clone());
        let roots = if state.roots.is_empty() {
            vec![root.clone()]
        } else {
            state.roots.clone()
        };
        let path = Path::new(&root);
        let root_paths: Vec<PathBuf> = roots.iter().map(PathBuf::from).collect();
        let trust = self.read_trust(&root, &roots).await;
        let models = self
            .service
            .list_models(Some(path))
            .await
            .unwrap_or_else(|_| ModelCatalog {
                providers: Vec::new(),
                selected: None,
            });
        let skills = self
            .service
            .list_skills(Some(path), Some(&root_paths))
            .await
            .unwrap_or_default();
        let mcp = self.service.mcp_status(&root, Some(&root_paths));
        let config = self
            .service
            .get_config_summary(Some(path))
            .await
            .ok()
            .map(|summary| crate::host::app::ProjectConfigView {
                provider: summary.provider,
                model: summary.model,
                reasoning_effort: summary.reasoning_effort,
                approval: summary.approval,
            });
        let name = Path::new(&root)
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .filter(|name| !name.is_empty())
            .unwrap_or_else(|| root.clone());
        let target = if same_root(path, Path::new(&self.task_root)) {
            WorkspaceTarget::Tasks
        } else if roots.len() > 1 {
            WorkspaceTarget::Project {
                root: root.clone(),
                roots: Some(roots.clone()),
            }
        } else {
            WorkspaceTarget::Project {
                root: root.clone(),
                roots: None,
            }
        };
        let recent_projects = self.filtered_recent_projects();
        Ok(ProjectSnapshot {
            root: root.clone(),
            roots,
            name,
            target,
            recent_projects,
            trust,
            config,
            models,
            skills,
            mcp,
            warnings: Vec::new(),
            session: None,
        })
    }

    /// 打开并切换到项目工作区；若已有会话则激活最近一条。
    pub async fn open_project(
        &self,
        path: &str,
        roots: Option<Vec<String>>,
    ) -> Result<ProjectSnapshot, RpcError> {
        let primary = self.assert_project_directory(path).await?;
        let resolved_roots = match roots {
            Some(items) if !items.is_empty() => {
                self.assert_workspace_roots(&items, Some(&primary)).await?
            }
            _ => vec![primary.clone()],
        };
        self.switch_workspace(primary.clone(), resolved_roots.clone())
            .await;
        self.remember_project(&primary, &resolved_roots).await;
        let page = self
            .service
            .list_sessions_page(
                Path::new(&primary),
                SessionListPageOptions {
                    limit: Some(1),
                    include_archived: false,
                    ..Default::default()
                },
            )
            .await;
        if let Some(latest) = page.items.first()
            && let Ok(context) = self.sessions_activate(&latest.id).await
            && let Some(project) = context.get("project")
            && let Ok(project) = serde_json::from_value::<ProjectSnapshot>(project.clone())
        {
            return Ok(project);
        }
        self.project_snapshot().await
    }

    /// 准备明确目标工作区，不自动恢复或创建会话。
    pub async fn prepare_workspace(
        &self,
        target: WorkspaceTarget,
    ) -> Result<ProjectSnapshot, RpcError> {
        let (root, roots) = self.resolve_workspace(&target).await?;
        self.switch_workspace(root.clone(), roots.clone()).await;
        self.remember_project(&root, &roots).await;
        self.project_snapshot().await
    }

    /// 把已有目录登记为工作区；不切换当前工作区。
    pub async fn register_project(
        &self,
        root: &str,
        name: Option<&str>,
        roots: Option<Vec<String>>,
    ) -> Result<Value, RpcError> {
        let primary = self.assert_project_directory(root).await?;
        let all = match roots {
            Some(items) if !items.is_empty() => {
                self.assert_workspace_roots(&items, Some(&primary)).await?
            }
            _ => vec![primary.clone()],
        };
        let display = name
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_owned)
            .unwrap_or_else(|| {
                Path::new(&primary)
                    .file_name()
                    .map(|name| name.to_string_lossy().into_owned())
                    .unwrap_or_else(|| primary.clone())
            });
        let extra = if all.len() > 1 {
            Some(all.clone())
        } else {
            None
        };
        self.lock_store()
            .remember_project(&primary, &display, extra.as_deref())
            .map_err(|error| RpcError::new(error.to_string()))?;
        Ok(json!({
            "project": { "root": primary, "name": display, "roots": all },
            "recentProjects": self.filtered_recent_projects(),
        }))
    }

    /// 在已选父目录下独占创建项目目录并登记；已存在则返回 project-exists。
    pub async fn create_project_directory(
        &self,
        parent: &str,
        name: &str,
    ) -> Result<Value, RpcError> {
        validate_project_name(name)?;
        let parent = assert_workspace_root(parent).await.map_err(|_| {
            workspace_error("invalid-project", "The parent folder is not accessible")
        })?;
        let root = Path::new(&parent).join(name);
        if same_root(&root, Path::new(&self.task_root)) {
            return Err(workspace_error(
                "invalid-project",
                "The tasks workspace cannot be selected as a project",
            ));
        }
        if let Err(error) = std::fs::create_dir(&root) {
            let code = if error.kind() == std::io::ErrorKind::AlreadyExists {
                "project-exists"
            } else {
                "project-create-failed"
            };
            let message = if code == "project-exists" {
                "A folder or file with that project name already exists"
            } else {
                "Could not create the project folder"
            };
            return Err(workspace_error(code, message));
        }
        let canonical = self
            .assert_project_directory(&root.to_string_lossy())
            .await?;
        self.register_project(&canonical, None, None).await
    }

    /// 校验一组待选目录（不登记）；越界或不可访问返回 invalid-project。
    pub async fn validate_picked_directories(
        &self,
        paths: &[String],
    ) -> Result<Vec<String>, RpcError> {
        self.assert_workspace_roots(paths, None).await
    }

    /// 只从最近列表移除已登记工作区。
    pub async fn forget_project(&self, root: &str) -> Result<Vec<RecentProject>, RpcError> {
        self.lock_store()
            .forget_project(root)
            .map_err(|error| RpcError::new(error.to_string()))?;
        Ok(self.filtered_recent_projects())
    }

    /// 已登记的工作区根：最近项目、当前工作区、任务根。
    async fn require_registered_root(&self, root: &str) -> Result<PathBuf, RpcError> {
        let path = Path::new(root);
        let canonical = assert_workspace_root(path).await.map_err(|_| {
            workspace_error("invalid-project", "The project folder is not accessible")
        })?;
        let active = self.workspace.lock().await.clone();
        let registered = self
            .lock_store()
            .recent_projects()
            .iter()
            .any(|project| same_root(Path::new(&project.root), Path::new(&canonical)))
            || active
                .project_root
                .as_deref()
                .is_some_and(|current| same_root(Path::new(current), Path::new(&canonical)))
            || same_root(Path::new(&canonical), Path::new(&self.task_root));
        if !registered {
            return Err(workspace_error(
                "invalid-project",
                "The project folder is not registered",
            ));
        }
        Ok(PathBuf::from(canonical))
    }

    pub async fn open_project_folder(&self, root: &str) -> Result<(), RpcError> {
        let root = self.require_registered_root(root).await?;
        open_path_in_file_manager(&root)
    }

    /// 打开任务根下由会话创建的任务子目录；只允许直接子目录，不要求登记为工作区。
    pub(crate) async fn open_task_workspace_folder(&self, root: &str) -> Result<(), RpcError> {
        let canonical = assert_workspace_root(Path::new(root)).await.map_err(|_| {
            workspace_error(
                "invalid-project",
                "The task workspace folder is not accessible",
            )
        })?;
        let parent_matches = Path::new(&canonical)
            .parent()
            .is_some_and(|parent| same_root(parent, Path::new(&self.task_root)));
        if !parent_matches {
            return Err(workspace_error(
                "invalid-project",
                "The task workspace folder is not accessible",
            ));
        }
        open_path_in_file_manager(Path::new(&canonical))
    }

    pub async fn open_terminal(&self, root: &str) -> Result<(), RpcError> {
        let root = self.require_registered_root(root).await?;
        open_terminal_at(&root)
    }

    /// 校验内嵌终端的工作目录：必须是已登记工作区，cwd 缺省取根目录，且最终目录位于根目录内。
    pub async fn resolve_terminal_cwd(
        &self,
        root: &str,
        cwd: Option<&str>,
    ) -> Result<String, RpcError> {
        let root = self.require_registered_root(root).await?;
        let Ok(root) = std::fs::canonicalize(&root) else {
            return Err(RpcError::new("Workspace root is not accessible"));
        };
        let target = match cwd.map(str::trim).filter(|value| !value.is_empty()) {
            Some(value) => lexical_normalize(Path::new(value)),
            None => root.clone(),
        };
        let Ok(cwd) = std::fs::canonicalize(&target) else {
            return Err(RpcError::new("Working directory does not exist"));
        };
        if !cwd.starts_with(&root) || !cwd.is_dir() {
            return Err(RpcError::new("Working directory is outside the workspace"));
        }
        Ok(terminal_display_path(&cwd))
    }

    pub async fn copy_project_path(&self, root: &str) -> Result<(), RpcError> {
        let root = self.require_registered_root(root).await?;
        write_clipboard(&root.to_string_lossy())
    }

    pub async fn copy_text(&self, text: &str) -> Result<(), RpcError> {
        write_clipboard(text)
    }

    pub async fn reveal_workspace_file(&self, path: &str) -> Result<(), RpcError> {
        let candidate = Path::new(path);
        if !candidate.is_absolute() {
            return Err(RpcError::new("Workspace path must be absolute"));
        }
        let normalized = lexical_normalize(candidate);
        let state = self.workspace.lock().await.clone();
        let mut roots = state.roots;
        if roots.is_empty() {
            roots.push(state.project_root.unwrap_or_else(|| self.task_root.clone()));
        }
        let inside = roots.iter().any(|root| {
            let root_norm = lexical_normalize(Path::new(root));
            normalized.starts_with(&root_norm)
        });
        if !inside {
            return Err(RpcError::new("Path is outside the current workspace"));
        }
        reveal_path_in_file_manager(&normalized)
    }

    pub async fn open_external(&self, url: &str) -> Result<(), RpcError> {
        let parsed = url::Url::parse(url).map_err(|_| RpcError::new("Invalid URL"))?;
        if !matches!(parsed.scheme(), "http" | "https" | "mailto") {
            return Err(RpcError::new("Only http(s) and mailto links are allowed"));
        }
        open_external_url(parsed.as_str())
    }

    /// 查询已登记工作区的本地分支；非 Git 仓库返回空列表。
    pub async fn git_branches(&self, root: &str) -> Result<Value, RpcError> {
        let root = self.require_registered_root(root).await?;
        let Some(branches) = list_git_branches(&root) else {
            return Ok(json!({ "branches": [] }));
        };
        let mut value = json!({ "branches": branches.branches });
        if let Some(current) = branches.current {
            value["current"] = json!(current);
        }
        Ok(value)
    }

    pub async fn git_workspace_status(&self, root: &str) -> Result<Value, RpcError> {
        let root = self.require_registered_root(root).await?;
        git_status(&root)
    }

    pub async fn git_workspace_diff(
        &self,
        root: &str,
        group: &str,
        path: &str,
    ) -> Result<Value, RpcError> {
        let root = self.require_registered_root(root).await?;
        if !matches!(group, "staged" | "unstaged" | "untracked") {
            return Err(RpcError::new("Invalid Git change group"));
        }
        if path.is_empty() || path.contains('\0') {
            return Err(RpcError::new("Invalid Git path"));
        }
        let normalized = lexical_normalize(&root.join(path));
        if !normalized.starts_with(&root) {
            return Err(RpcError::new("Invalid Git path"));
        }
        git_diff(&root, group, path, &normalized)
    }

    pub async fn git_checkout(&self, root: &str, branch: &str) -> Result<Value, RpcError> {
        let root = self.require_registered_root(root).await?;
        let Some(info) = list_git_branches(&root) else {
            return Err(RpcError::coded(
                "branch-not-found",
                "The selected branch does not exist or was deleted.",
            ));
        };
        if !info.branches.iter().any(|item| item == branch) {
            return Err(RpcError::coded(
                "branch-not-found",
                "The selected branch does not exist or was deleted.",
            ));
        }
        if info.current.as_deref() == Some(branch) {
            return Ok(json!({ "branch": branch }));
        }
        let status = git_output(&root, &["status", "--porcelain"]).map_err(|_| {
            RpcError::coded(
                "git-checkout-failed",
                "Could not read the Git working tree status. Try again later.",
            )
        })?;
        if !status.trim().is_empty() {
            return Err(RpcError::coded(
                "worktree-dirty",
                "The project has uncommitted changes and cannot switch branches. Commit or stash them first.",
            ));
        }
        git_output(&root, &["checkout", "--quiet", branch]).map_err(|_| {
            RpcError::coded(
                "git-checkout-failed",
                "Failed to switch branches. Check Git status and try again.",
            )
        })?;
        Ok(json!({ "branch": branch }))
    }
}

fn lexical_normalize(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

fn git_output(root: &Path, args: &[&str]) -> Result<String, String> {
    let output = Command::new("git")
        .args(args)
        .current_dir(root)
        .output()
        .map_err(|error| error.to_string())?;
    let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
    let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
    if output.status.success() {
        Ok(stdout)
    } else {
        Err(format!("{stderr}{stdout}"))
    }
}

fn is_git_missing_or_not_repo(message: &str) -> bool {
    let lower = message.to_ascii_lowercase();
    lower.contains("not a git repository")
        || lower.contains("not recognized as an internal or external command")
        || lower.contains("enoent")
        || lower.contains("cannot find the file")
}

struct GitBranches {
    branches: Vec<String>,
    current: Option<String>,
}

fn list_git_branches(root: &Path) -> Option<GitBranches> {
    let inside = git_output(root, &["rev-parse", "--is-inside-work-tree"]).ok()?;
    if inside.trim() != "true" {
        return None;
    }
    let output = git_output(
        root,
        &["for-each-ref", "--format=%(refname:short)", "refs/heads"],
    )
    .ok()?;
    let branches = output
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .map(str::to_owned)
        .collect();
    let current = git_output(root, &["symbolic-ref", "--short", "-q", "HEAD"])
        .ok()
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty());
    Some(GitBranches { branches, current })
}

fn git_op(status: char) -> &'static str {
    match status {
        'A' | '?' => "create",
        'D' => "delete",
        _ => "modify",
    }
}

fn git_status(root: &Path) -> Result<Value, RpcError> {
    let inside = match git_output(root, &["rev-parse", "--is-inside-work-tree"]) {
        Ok(value) => value,
        Err(message) if is_git_missing_or_not_repo(&message) => {
            return Ok(json!({ "staged": [], "unstaged": [], "untracked": [] }));
        }
        Err(message) => return Err(RpcError::new(message)),
    };
    if inside.trim() != "true" {
        return Ok(json!({ "staged": [], "unstaged": [], "untracked": [] }));
    }
    let output = git_output(
        root,
        &[
            "status",
            "--porcelain=v1",
            "--untracked-files=all",
            "--no-renames",
            "-z",
        ],
    )
    .map_err(RpcError::new)?;
    let mut staged = Vec::new();
    let mut unstaged = Vec::new();
    let mut untracked = Vec::new();
    for entry in output.split('\0') {
        let chars: Vec<char> = entry.chars().collect();
        if chars.len() < 4 {
            continue;
        }
        let index = chars[0];
        let worktree = chars[1];
        let path: String = chars[3..].iter().collect();
        if index == '?' && worktree == '?' {
            untracked.push(json!({ "path": path, "op": "create" }));
            continue;
        }
        if index != ' ' {
            staged.push(json!({ "path": path, "op": git_op(index) }));
        }
        if worktree != ' ' {
            unstaged.push(json!({ "path": path, "op": git_op(worktree) }));
        }
    }
    Ok(json!({ "staged": staged, "unstaged": unstaged, "untracked": untracked }))
}

fn git_diff(root: &Path, group: &str, path: &str, absolute: &Path) -> Result<Value, RpcError> {
    if group != "untracked" {
        let mut args = vec!["--literal-pathspecs", "diff"];
        if group == "staged" {
            args.push("--cached");
        }
        args.extend([
            "--no-ext-diff",
            "--no-textconv",
            "--no-color",
            "--no-renames",
            "--unified=3",
            "--",
            path,
        ]);
        let patch = git_output(root, &args).map_err(RpcError::new)?;
        let parsed = parse_git_patch(&patch);
        let binary = patch.contains("Binary files ");
        return Ok(json!({
            "path": path,
            "group": group,
            "hunks": parsed.hunks,
            "added": parsed.added,
            "removed": parsed.removed,
            "binary": binary,
            "truncated": false,
        }));
    }
    let metadata =
        std::fs::metadata(absolute).map_err(|_| RpcError::new("Git path does not exist"))?;
    if !metadata.is_file() {
        return Err(RpcError::new("Git path is not a regular file"));
    }
    if metadata.len() as usize > GIT_DIFF_MAX_BYTES {
        return Ok(json!({
            "path": path, "group": group, "hunks": [], "added": 0, "removed": 0,
            "binary": false, "truncated": true,
        }));
    }
    let bytes = std::fs::read(absolute).map_err(|error| RpcError::new(error.to_string()))?;
    let decoded = decode_diff_text(Some(&bytes), Some(GIT_DIFF_MAX_BYTES));
    if decoded.binary {
        return Ok(json!({
            "path": path, "group": group, "hunks": [], "added": 0, "removed": 0,
            "binary": true, "truncated": false,
        }));
    }
    let text = decoded.text.unwrap_or_default();
    let diff = diff_lines(None, Some(&text), DiffOptions::default());
    let value = serde_json::to_value(&diff).map_err(|error| RpcError::new(error.to_string()))?;
    Ok(json!({
        "path": path,
        "group": group,
        "hunks": value.get("hunks").cloned().unwrap_or(json!([])),
        "added": value.get("added").cloned().unwrap_or(json!(0)),
        "removed": value.get("removed").cloned().unwrap_or(json!(0)),
        "binary": false,
        "truncated": false,
    }))
}

struct ParsedPatch {
    hunks: Vec<Value>,
    added: u32,
    removed: u32,
}

fn parse_git_patch(patch: &str) -> ParsedPatch {
    let lines: Vec<&str> = patch
        .split('\n')
        .map(|line| line.trim_end_matches('\r'))
        .collect();
    let mut hunks = Vec::new();
    let mut added = 0u32;
    let mut removed = 0u32;
    let mut index = 0usize;
    while index < lines.len() {
        let Some(header) = parse_hunk_header(lines[index]) else {
            index += 1;
            continue;
        };
        let (old_start, old_count, new_start, new_count) = header;
        let mut old_line = old_start;
        let mut new_line = new_start;
        let mut hunk_lines = Vec::new();
        index += 1;
        while index < lines.len() {
            let line = lines[index];
            if line.starts_with("@@ ") || line.starts_with("diff --git ") {
                break;
            }
            if line.starts_with("\\ No newline") {
                index += 1;
                continue;
            }
            let mut chars = line.chars();
            let Some(marker) = chars.next() else {
                break;
            };
            let text: String = chars.collect();
            match marker {
                ' ' => {
                    hunk_lines.push(json!({ "kind": "equal", "oldLine": old_line, "newLine": new_line, "text": text }));
                    old_line += 1;
                    new_line += 1;
                }
                '+' => {
                    hunk_lines.push(json!({ "kind": "add", "newLine": new_line, "text": text }));
                    new_line += 1;
                    added += 1;
                }
                '-' => {
                    hunk_lines.push(json!({ "kind": "remove", "oldLine": old_line, "text": text }));
                    old_line += 1;
                    removed += 1;
                }
                _ => {
                    break;
                }
            }
            index += 1;
        }
        hunks.push(json!({
            "oldStart": old_start,
            "oldCount": old_count,
            "newStart": new_start,
            "newCount": new_count,
            "lines": hunk_lines,
        }));
    }
    ParsedPatch {
        hunks,
        added,
        removed,
    }
}

fn parse_hunk_header(line: &str) -> Option<(u32, u32, u32, u32)> {
    let rest = line.strip_prefix("@@ -")?;
    let (old_part, rest) = rest.split_once(" +")?;
    let (new_part, _) = rest.split_once(" @@")?;
    let parse_pair = |part: &str| -> Option<(u32, u32)> {
        match part.split_once(',') {
            Some((start, count)) => Some((start.parse().ok()?, count.parse().ok()?)),
            None => Some((part.parse().ok()?, 1)),
        }
    };
    let (old_start, old_count) = parse_pair(old_part)?;
    let (new_start, new_count) = parse_pair(new_part)?;
    Some((old_start, old_count, new_start, new_count))
}

#[cfg(target_os = "windows")]
fn open_path_in_file_manager(path: &Path) -> Result<(), RpcError> {
    Command::new("explorer.exe")
        .arg(path)
        .spawn()
        .map(|_| ())
        .map_err(|error| workspace_error("open-folder-failed", &error.to_string()))
}

#[cfg(target_os = "macos")]
fn open_path_in_file_manager(path: &Path) -> Result<(), RpcError> {
    Command::new("open")
        .arg(path)
        .spawn()
        .map(|_| ())
        .map_err(|error| workspace_error("open-folder-failed", &error.to_string()))
}

#[cfg(all(unix, not(target_os = "macos")))]
fn open_path_in_file_manager(path: &Path) -> Result<(), RpcError> {
    Command::new("xdg-open")
        .arg(path)
        .spawn()
        .map(|_| ())
        .map_err(|error| workspace_error("open-folder-failed", &error.to_string()))
}

#[cfg(target_os = "windows")]
fn reveal_path_in_file_manager(path: &Path) -> Result<(), RpcError> {
    Command::new("explorer.exe")
        .arg(format!("/select,{}", path.to_string_lossy()))
        .spawn()
        .map(|_| ())
        .map_err(|error| workspace_error("open-folder-failed", &error.to_string()))
}

#[cfg(target_os = "macos")]
fn reveal_path_in_file_manager(path: &Path) -> Result<(), RpcError> {
    Command::new("open")
        .args(["-R"])
        .arg(path)
        .spawn()
        .map(|_| ())
        .map_err(|error| workspace_error("open-folder-failed", &error.to_string()))
}

#[cfg(all(unix, not(target_os = "macos")))]
fn reveal_path_in_file_manager(path: &Path) -> Result<(), RpcError> {
    let parent = path.parent().unwrap_or(path);
    Command::new("xdg-open")
        .arg(parent)
        .spawn()
        .map(|_| ())
        .map_err(|error| workspace_error("open-folder-failed", &error.to_string()))
}

#[cfg(target_os = "windows")]
fn open_terminal_at(root: &Path) -> Result<(), RpcError> {
    use std::os::windows::process::CommandExt;
    const CREATE_NEW_CONSOLE: u32 = 0x0000_0010;
    Command::new("cmd.exe")
        .args(["/K"])
        .current_dir(root)
        .creation_flags(CREATE_NEW_CONSOLE)
        .spawn()
        .map(|_| ())
        .map_err(|error| workspace_error("open-folder-failed", &error.to_string()))
}

#[cfg(target_os = "macos")]
fn open_terminal_at(root: &Path) -> Result<(), RpcError> {
    Command::new("open")
        .args(["-a", "Terminal"])
        .arg(root)
        .spawn()
        .map(|_| ())
        .map_err(|error| workspace_error("open-folder-failed", &error.to_string()))
}

#[cfg(all(unix, not(target_os = "macos")))]
fn open_terminal_at(root: &Path) -> Result<(), RpcError> {
    Command::new("x-terminal-emulator")
        .current_dir(root)
        .spawn()
        .map(|_| ())
        .map_err(|error| workspace_error("open-folder-failed", &error.to_string()))
}

#[cfg(target_os = "windows")]
fn write_clipboard(text: &str) -> Result<(), RpcError> {
    use std::io::Write;
    let mut child = Command::new("clip.exe")
        .stdin(std::process::Stdio::piped())
        .spawn()
        .map_err(|error| RpcError::new(error.to_string()))?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin
            .write_all(text.as_bytes())
            .map_err(|error| RpcError::new(error.to_string()))?;
    }
    child
        .wait()
        .map_err(|error| RpcError::new(error.to_string()))?;
    Ok(())
}

#[cfg(target_os = "macos")]
fn write_clipboard(text: &str) -> Result<(), RpcError> {
    use std::io::Write;
    let mut child = Command::new("pbcopy")
        .stdin(std::process::Stdio::piped())
        .spawn()
        .map_err(|error| RpcError::new(error.to_string()))?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin
            .write_all(text.as_bytes())
            .map_err(|error| RpcError::new(error.to_string()))?;
    }
    child
        .wait()
        .map_err(|error| RpcError::new(error.to_string()))?;
    Ok(())
}

#[cfg(all(unix, not(target_os = "macos")))]
fn write_clipboard(text: &str) -> Result<(), RpcError> {
    use std::io::Write;
    let mut child = Command::new("xclip")
        .args(["-selection", "clipboard"])
        .stdin(std::process::Stdio::piped())
        .spawn()
        .map_err(|error| RpcError::new(error.to_string()))?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin
            .write_all(text.as_bytes())
            .map_err(|error| RpcError::new(error.to_string()))?;
    }
    child
        .wait()
        .map_err(|error| RpcError::new(error.to_string()))?;
    Ok(())
}

#[cfg(target_os = "windows")]
fn open_external_url(url: &str) -> Result<(), RpcError> {
    Command::new("rundll32.exe")
        .args(["url.dll,FileProtocolHandler", url])
        .spawn()
        .map(|_| ())
        .map_err(|error| RpcError::new(error.to_string()))
}

#[cfg(target_os = "macos")]
fn open_external_url(url: &str) -> Result<(), RpcError> {
    Command::new("open")
        .arg(url)
        .spawn()
        .map(|_| ())
        .map_err(|error| RpcError::new(error.to_string()))
}

#[cfg(all(unix, not(target_os = "macos")))]
fn open_external_url(url: &str) -> Result<(), RpcError> {
    Command::new("xdg-open")
        .arg(url)
        .spawn()
        .map(|_| ())
        .map_err(|error| RpcError::new(error.to_string()))
}

fn terminal_display_path(path: &Path) -> String {
    let text = path.to_string_lossy();
    #[cfg(windows)]
    {
        text.strip_prefix(r"\\?\").unwrap_or(&text).to_string()
    }
    #[cfg(not(windows))]
    {
        text.into_owned()
    }
}
