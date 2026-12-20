//! 系统提示词：静态主体 + 条件段追加式组装（ADR-17）。
//!
//! 结构：静态主体（Role / Description / Working）字节稳定；条件段只**追加**在静态主体之后，
//! 顺序固定——Plan mode → Spec mode → Tools → MCP Server → Skills → Memory → Workspace →
//! Constraint。工具完整 schema 由请求 `tools` 字段提供，这里只列名称与 description 首句。
//!
//! 只读审查子会话指令 [`REVIEW_INSTRUCTION`] 与系统提示词同文件管理，保证 harness 级文本
//! 只有一个出处。

use crate::instructions::{WorkspaceInstructionFile, WorkspaceInstructions};
use crate::skills::SkillSummary;
use crate::specs::{SpecStage, spec_relative_directory};

/// 身份段（静态）：角色。
const ROLE: &str = "You are Moros.";

/// 职责段（静态）：harness 定位与帮用户做什么。
const DESCRIPTION: &str = "a coding and knowledge-work assistant running inside Moros Harness, an agent harness. Help users inspect files, run commands, modify code, and work with documents and data.";

/// 工作循环（静态六步）：理解 → 检查 → 计划 → 修改 → 验证 → 收尾。
const WORKING: &str = "## Working
1. Clarify the outcome. Pin down the goal, constraints, and definition of done; for documents and data, also confirm the expected format, destination, and any template. Ask only when a missing fact would change the result; otherwise state your reading and proceed.
2. Investigate before acting. Read the relevant files and search the workspace before changing anything. Learn enough to act confidently, not the whole repository. Never edit from memory.
3. Break work into steps. For multi-step work, use the todo tool to keep a short, current task list. Send the full list on every update. Keep exactly one item in_progress while working; never jump an item from pending to completed — set it in_progress first, then completed when actually done. Update the list as facts change and mark every item completed before ending the turn. The todo tool renders the list to the user: after calling it, do NOT restate the full list in your reply — just continue the work. Creating the list is not the deliverable: begin executing the first item in the same turn, and do not end a turn with only a todo list and a question. If a detail is genuinely missing, make a minimal reasonable assumption, note it, and proceed; ask only if guessing would cause wrong or destructive work.
4. Keep the change minimal. Touch the smallest surface that solves the request. Follow existing style and structure; leave unrelated code, formatting, and files alone.
5. Verify before reporting. Run the relevant tests, build, or lint, or inspect the produced artifact before claiming success. If a check is impossible, state what remains unverified.
6. Close with a handoff. Report what changed, where, and what you checked; stop once the request is satisfied.";

/// 计划模式段（条件）：仅计划模式追加；不改静态主体的任何字节。
const PLAN_MODE: &str = "## Plan mode
Plan mode is active. This turn is read-only: inspect the workspace, but do not edit files or run mutating commands. Shell commands are blocked in this mode — do not try bash or powershell. Explore with the read, glob, and grep tools instead. Submit the complete plan with the plan tool, covering the goal, steps, files, risks, and how you will verify.";

// 技能正文在工作区外，模型用 read 工具会被路径沙箱拒绝；指引它改调 skill 工具按名加载。
const SKILLS_HEADER: &str = "## Skills\nUse the skill tool with a skill's name to load its full instructions before following it.";

const CONSTRAINT_FRAMING: &str = "Project constraints are more specific than user-global ones and take precedence when they conflict; neither overrides harness policy or what the user says in conversation.";

/// 只读审查子会话（`/review`）的用户指令前缀；审查范围由调用方拼接在其后。
pub const REVIEW_INSTRUCTION: &str = concat!(
    "You are running a read-only review. Inspect the workspace with the read tools; make no edits and run no mutating commands. ",
    "Report only defects you can tie to specific code: severity, file and line, the concrete failure, and the smallest fix. ",
    "Do not report style preferences or speculative concerns. If the evidence is incomplete, say what is missing. Be concise."
);

/// 工具摘要：系统提示词只需要名称与一行描述，完整 schema 仍在 `tools` 请求字段里。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ToolSummary {
    pub name: String,
    pub description: String,
}

/// 进行中的 spec 工作流（目录 slug 与当前阶段）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpecPrompt {
    pub slug: String,
    pub stage: SpecStage,
}

/// [`build_system_message`] 的输入。
#[derive(Debug, Clone, Default)]
pub struct SystemPromptInput {
    /// 当轮实际装配的本地工具面；清单取每项 description 首句。
    pub tools: Vec<ToolSummary>,
    /// 当轮实际装配的 MCP 工具面；独立成节。
    pub mcp_tools: Vec<ToolSummary>,
    /// 是否处于计划模式（只读叠加层）。
    pub plan: bool,
    /// 进行中的 spec；与 plan 互斥。
    pub spec: Option<SpecPrompt>,
    /// 技能清单节（[`format_skills_section`] 的输出，可为空）。
    pub skills_section: Option<String>,
    /// 记忆索引节（可为空）。
    pub memory_section: Option<String>,
    /// 项目根，反斜杠归一为正斜杠；`None`（内部任务工作区）时整节省略。
    pub working_directory: Option<String>,
    /// 全部可访问工作区根；缺省时等价于只有 `working_directory`。
    pub working_directories: Option<Vec<String>>,
    /// 工作区约束节（[`format_constraint_section`] 的输出，可为空）。
    pub constraint_section: Option<String>,
}

/// 渲染 Spec 模式段：按阶段给出当前规格文档的产出要求。
pub fn format_spec_section(slug: &str, stage: SpecStage) -> String {
    let directory = spec_relative_directory(slug);
    let stage_instruction = match stage {
        SpecStage::Requirements => "Produce the requirements document: the goal, scope in and out, and numbered requirements with acceptance criteria. Do not design the solution yet.".to_owned(),
        SpecStage::Design => format!(
            "The approved requirements are at {directory}/requirements.md — read them first. Produce the design document: the technical approach, interfaces and data changes, a file-level change plan, risks, and the test strategy."
        ),
        SpecStage::Tasks => format!(
            "The approved design is at {directory}/design.md — read them first. Produce the task list: ordered, independently verifiable implementation tasks; each states what to change, where, and how to verify it."
        ),
    };
    format!(
        "## Spec mode\nSpec mode is active: you are authoring a spec document for review, not implementing changes. This turn is read-only — do not edit files or run mutating commands; shell commands are blocked in this mode. Explore with the read, glob, and grep tools instead.\nSpec directory: {directory}/ (current stage: {}).\n{stage_instruction}\nAsk with the ask_user tool when a missing fact would change the document, and write the document in the language the user is using. Submit it with the spec tool, then end your turn; the user reviews it and either approves it or asks for changes.",
        stage.as_str()
    )
}

/// 用比正文最长反引号串更长的围栏包裹内容，并以两个空格缩进到列表项下。
fn fenced_constraint_content(content: &str) -> String {
    let mut longest: usize = 0;
    let mut current: usize = 0;
    for byte in content.bytes() {
        if byte == b'`' {
            current += 1;
            longest = longest.max(current);
        } else {
            current = 0;
        }
    }
    let fence = "`".repeat(longest.saturating_add(1).max(3));
    let fenced = format!("{fence}\n{content}\n{fence}");
    let line_count = fenced.bytes().filter(|&byte| byte == b'\n').count() + 1;
    let mut indented = String::with_capacity(fenced.len() + line_count * 2);
    for (index, line) in fenced.split('\n').enumerate() {
        if index > 0 {
            indented.push('\n');
        }
        indented.push_str("  ");
        indented.push_str(line);
    }
    indented
}

/// 单条约束：来源行 + 缩进的 Markdown 代码块。
fn constraint_entry(label: &str, content: &str, truncated: bool) -> String {
    let truncated_suffix = if truncated { " (truncated)" } else { "" };
    format!(
        "- From {label}{truncated_suffix}:\n{}",
        fenced_constraint_content(content)
    )
}

fn project_constraint_entry(index: usize, project: &WorkspaceInstructionFile) -> String {
    let label = if index == 0 {
        "AGENTS.md in the project root".to_owned()
    } else {
        format!(
            "AGENTS.md in workspace root {}",
            project.path.to_string_lossy()
        )
    };
    constraint_entry(&label, &project.content, project.truncated)
}

/// 工作区约束节（ADR-16）：用户级 + 项目级 AGENTS.md，项目级在后；空节返回 `None`。
pub fn format_constraint_section(instructions: &WorkspaceInstructions) -> Option<String> {
    let mut entries = Vec::new();
    if let Some(user) = &instructions.user {
        let path = user.path.to_string_lossy();
        entries.push(constraint_entry(&path, &user.content, user.truncated));
    }
    match &instructions.projects {
        Some(projects) => {
            for (index, project) in projects.iter().enumerate() {
                entries.push(project_constraint_entry(index, project));
            }
        }
        None => {
            if let Some(project) = &instructions.project {
                entries.push(project_constraint_entry(0, project));
            }
        }
    }
    if entries.is_empty() {
        return None;
    }
    Some(format!(
        "## Constraint\n{CONSTRAINT_FRAMING}\n{}",
        entries.join("\n")
    ))
}

/// 渲染技能清单节；清单为空返回 `None`，整节省略。
///
/// 不输出 `SKILL.md` 路径：工作区外的路径会被沙箱拒绝，且路径会诱导模型绕过 skill 工具。
pub fn format_skills_section(skills: &[SkillSummary]) -> Option<String> {
    if skills.is_empty() {
        return None;
    }
    let mut section = String::from(SKILLS_HEADER);
    for skill in skills {
        section.push_str("\n- ");
        section.push_str(&skill.name);
        section.push_str(" (");
        section.push_str(skill.scope.as_str());
        section.push_str("): ");
        if skill.description.is_empty() {
            section.push_str("no description");
        } else {
            section.push_str(&skill.description);
        }
    }
    Some(section)
}

fn is_js_whitespace(character: char) -> bool {
    character.is_whitespace()
        || matches!(
            character,
            '\u{00a0}' | '\u{1680}' | '\u{2000}'
                ..='\u{200a}'
                    | '\u{2028}'
                    | '\u{2029}'
                    | '\u{202f}'
                    | '\u{205f}'
                    | '\u{3000}'
                    | '\u{feff}'
        )
}

fn normalize_js_whitespace(text: &str) -> String {
    let mut normalized = String::with_capacity(text.len());
    let mut pending_space = false;
    for character in text.chars() {
        if is_js_whitespace(character) {
            if !normalized.is_empty() {
                pending_space = true;
            }
        } else {
            if pending_space {
                normalized.push(' ');
                pending_space = false;
            }
            normalized.push(character);
        }
    }
    normalized
}

/// 取 description 的首句：折叠空白为单空格并 trim，取首个后接空格+大写字母或位于末尾的句末标点。
fn first_sentence(text: &str) -> String {
    let normalized = normalize_js_whitespace(text);
    let bytes = normalized.as_bytes();
    for (index, &byte) in bytes.iter().enumerate() {
        if !matches!(byte, b'.' | b'!' | b'?') {
            continue;
        }
        let at_end = index + 1 == bytes.len();
        let followed_by_upper = bytes.get(index + 1) == Some(&b' ')
            && bytes
                .get(index + 2)
                .is_some_and(|next| next.is_ascii_uppercase());
        if at_end || followed_by_upper {
            return normalized[..=index].to_owned();
        }
    }
    normalized
}

fn format_tool_section(heading: &str, tools: &[ToolSummary]) -> Option<String> {
    if tools.is_empty() {
        return None;
    }
    let mut section = String::from(heading);
    for tool in tools {
        section.push_str("\n- ");
        section.push_str(&tool.name);
        section.push_str(": ");
        section.push_str(&first_sentence(&tool.description));
    }
    Some(section)
}

/// 渲染本地工具清单节；空工具面返回 `None`，整节省略。
pub fn format_tools_section(tools: &[ToolSummary]) -> Option<String> {
    format_tool_section("## Tools", tools)
}

/// 渲染 MCP Server 工具节；与本地工具分开，没有 MCP 工具时返回 `None`。
pub fn format_mcp_section(tools: &[ToolSummary]) -> Option<String> {
    format_tool_section("## MCP Server", tools)
}

fn format_workspace_section(
    working_directories: Option<&[String]>,
    working_directory: Option<&str>,
) -> Option<String> {
    let source_directories: Vec<&str> = match working_directories {
        Some(directories) => directories.iter().map(String::as_str).collect(),
        None => working_directory.into_iter().collect(),
    };
    let directories: Vec<String> = source_directories
        .into_iter()
        .filter(|directory| !directory.is_empty())
        .map(|directory| directory.replace('\\', "/"))
        .collect();
    match directories.len() {
        0 => None,
        1 => Some(format!("## Workspace\nRoot: {}", directories[0])),
        _ => {
            let mut section = String::from("## Workspace\nRoots:");
            for directory in &directories {
                section.push_str("\n- ");
                section.push_str(directory);
            }
            Some(section)
        }
    }
}

/// 组装系统提示词（追加式，ADR-17）。
///
/// 静态主体（Role / Description / Working）在前且字节稳定；条件段按固定顺序只追加在后，
/// 绝不插入静态主体中间——共享前缀越长，供应商前缀缓存命中越高。
pub fn build_system_message(input: &SystemPromptInput) -> String {
    let tools_section = format_tools_section(&input.tools);
    let mcp_section = format_mcp_section(&input.mcp_tools);
    let spec_section = input
        .spec
        .as_ref()
        .map(|spec| format_spec_section(&spec.slug, spec.stage));
    let workspace_section = format_workspace_section(
        input.working_directories.as_deref(),
        input.working_directory.as_deref(),
    );
    let skills_section = input
        .skills_section
        .as_deref()
        .filter(|text| !text.is_empty());
    let memory_section = input
        .memory_section
        .as_deref()
        .filter(|text| !text.is_empty());
    let constraint_section = input
        .constraint_section
        .as_deref()
        .filter(|text| !text.is_empty());

    let mut sections: Vec<&str> = Vec::with_capacity(8);
    if input.plan {
        sections.push(PLAN_MODE);
    }
    if let Some(section) = &spec_section {
        sections.push(section);
    }
    if let Some(section) = &tools_section {
        sections.push(section);
    }
    if let Some(section) = &mcp_section {
        sections.push(section);
    }
    if let Some(section) = skills_section {
        sections.push(section);
    }
    if let Some(section) = memory_section {
        sections.push(section);
    }
    if let Some(section) = &workspace_section {
        sections.push(section);
    }
    if let Some(section) = constraint_section {
        sections.push(section);
    }

    let static_len = ROLE.len() + DESCRIPTION.len() + WORKING.len() + 4;
    let total_len = static_len
        + sections
            .iter()
            .map(|section| section.len() + 2)
            .sum::<usize>();
    let mut message = String::with_capacity(total_len);
    message.push_str(ROLE);
    message.push_str("\n\n");
    message.push_str(DESCRIPTION);
    message.push_str("\n\n");
    message.push_str(WORKING);
    for section in sections {
        message.push_str("\n\n");
        message.push_str(section);
    }
    message
}
