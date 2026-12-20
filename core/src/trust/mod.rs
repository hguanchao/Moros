//! 工作区信任门控（对应原 `packages/core/src/trust.ts`）。
//!
//! 持久化决定存放在全局 `config.toml` 的 `[trusts]` 表（路径键 → true/false），
//! 一次性“仅本次运行信任”由调用方在进程内存的集合中维护。解析顺序：
//! session-only 覆盖 → `[trusts]`（含最近的祖先条目继承）→ 项目没有受保护资源
//! 时视为可信 → 否则返回 `None`，由端侧询问用户。

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use tokio::task::JoinSet;

use crate::config::AppConfig;
use crate::session::normalize_project_root;
use crate::session::project_dir::resolve_project_path;

/// 触发工作区信任门控的项目资源；仅包含实际存在的路径。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WorkspaceTrustResources {
    pub project_config: Option<PathBuf>,
    pub skills_directory: Option<PathBuf>,
    pub agents_file: Option<PathBuf>,
}

/// 只看路径是否存在（跟随符号链接，任何异常都视为不存在）。
async fn path_exists(path: &Path) -> bool {
    tokio::fs::metadata(path).await.is_ok()
}

/// 探测项目根下需要工作区信任的资源：`.moros/project.toml`、
/// `.moros/skills`、`AGENTS.md`。返回的路径保留项目根原有大小写。
pub async fn workspace_trust_resources(project_root: &Path) -> WorkspaceTrustResources {
    let base = resolve_project_path(project_root);
    let config_dir = base.join(".moros");
    let project_config = config_dir.join("project.toml");
    let skills_directory = config_dir.join("skills");
    let agents_file = base.join("AGENTS.md");

    let (has_project_config, has_skills_directory, has_agents_file) = tokio::join!(
        path_exists(&project_config),
        path_exists(&skills_directory),
        path_exists(&agents_file),
    );

    WorkspaceTrustResources {
        project_config: has_project_config.then_some(project_config),
        skills_directory: has_skills_directory.then_some(skills_directory),
        agents_file: has_agents_file.then_some(agents_file),
    }
}

/// 项目根下存在任意受保护资源时返回 `true`。
pub async fn requires_workspace_trust(project_root: &Path) -> bool {
    let resources = workspace_trust_resources(project_root).await;
    resources.project_config.is_some()
        || resources.skills_directory.is_some()
        || resources.agents_file.is_some()
}

/// 查 `[trusts]` 表：所有键先做根目录归一化，再从项目根向父目录逐级查找，
/// 最近命中的条目生效。`BTreeMap` 的键顺序是确定的；正常写入的唯一规范化键
/// 场景下与 TS 对象插入顺序无差异。
pub fn stored_trust_decision(config: &AppConfig, project_root: &Path) -> Option<bool> {
    let table = config.trusts.as_ref()?;
    let mut normalized: HashMap<PathBuf, bool> = HashMap::with_capacity(table.len());
    for (key, value) in table {
        normalized.insert(normalize_project_root(Path::new(key)), *value);
    }

    let mut current = normalize_project_root(project_root);
    loop {
        if let Some(&decision) = normalized.get(&current) {
            return Some(decision);
        }
        current = current.parent()?.to_path_buf();
    }
}

/// 解析单个项目根的信任状态：
/// `Some(true)` 已信任、`Some(false)` 明确拒绝、`None` 待端侧询问。
pub async fn resolve_workspace_trust(
    config: &AppConfig,
    project_root: &Path,
    session_trusted: Option<&HashSet<PathBuf>>,
) -> Option<bool> {
    let normalized = normalize_project_root(project_root);
    if session_trusted.is_some_and(|trusted| trusted.contains(&normalized)) {
        return Some(true);
    }
    if let Some(decision) = stored_trust_decision(config, project_root) {
        return Some(decision);
    }
    if requires_workspace_trust(project_root).await {
        None
    } else {
        Some(true)
    }
}

/// 聚合多个项目根的信任状态：任一 `false` → `false`；否则任一未决定 →
/// `None`；否则 `true`（空数组返回 `true`）。只对需要探测文件系统的根并发执行
/// 资源检查；一旦发现 stored `false` 立即返回。
pub async fn resolve_workspace_trust_for_roots<P: AsRef<Path>>(
    config: &AppConfig,
    project_roots: &[P],
    session_trusted: Option<&HashSet<PathBuf>>,
) -> Option<bool> {
    let mut pending = JoinSet::new();
    for root in project_roots {
        let root = root.as_ref();
        let normalized = normalize_project_root(root);
        if session_trusted.is_some_and(|trusted| trusted.contains(&normalized)) {
            continue;
        }
        if let Some(decision) = stored_trust_decision(config, root) {
            if !decision {
                return Some(false);
            }
            continue;
        }
        let root = root.to_path_buf();
        pending.spawn(async move { requires_workspace_trust(&root).await });
    }

    let mut undecided = false;
    while let Some(result) = pending.join_next().await {
        match result {
            Ok(true) | Err(_) => undecided = true,
            Ok(false) => {}
        }
    }
    if undecided { None } else { Some(true) }
}

/// 信任确认页展示的项目技能文件列表：只检查 `skills_directory` 顶层各目录下
/// 是否直接存在 `SKILL.md`，不递归、不读取内容，结果按路径排序。
pub async fn trust_prompt_skill_files(skills_directory: &Path) -> Vec<PathBuf> {
    let mut entries = match tokio::fs::read_dir(skills_directory).await {
        Ok(entries) => entries,
        Err(_) => return Vec::new(),
    };

    let mut pending = JoinSet::new();
    loop {
        match entries.next_entry().await {
            Ok(Some(entry)) => {
                let skill_file = entry.path().join("SKILL.md");
                pending.spawn(async move {
                    if path_exists(&skill_file).await {
                        Some(skill_file)
                    } else {
                        None
                    }
                });
            }
            Ok(None) => break,
            Err(_) => break,
        }
    }

    let mut files = Vec::new();
    while let Some(result) = pending.join_next().await {
        if let Ok(Some(file)) = result {
            files.push(file);
        }
    }
    files.sort();
    files
}
