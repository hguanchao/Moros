//! 内置工具统一装配：固定顺序组装基础工具，并按选项追加 LSP 与 task 工具。
//!
//! 对应原 `packages/core/src/tools/builtin.ts`。不包含管线策略或权限判断。

use std::collections::HashMap;
use std::sync::Arc;

use crate::config::ProxyMode;
use crate::tools::Tool;
use crate::tools::builtins::{
    EditTool, GlobTool, GrepTool, LspManager as ToolLspManager, ReadTool, ShellTool,
    ShellToolOptions, TaskRunner, TaskTool, TodoTool, WebFetchOptions, WebFetchTool, WebSearchTool,
    WriteTool, create_lsp_tools,
};

/// 内置工具组装选项；`task_runner` 缺省时不装配 `task` 工具，`lsp_manager` 缺省时不装配 `lsp_*` 工具。
#[derive(Clone, Default)]
pub struct BuiltinToolOptions {
    pub shell_path: Option<String>,
    pub platform: Option<String>,
    pub env: Option<HashMap<String, String>>,
    pub timeout_ms: Option<u64>,
    pub task_runner: Option<TaskRunner>,
    pub proxy_mode: Option<ProxyMode>,
    pub http_proxy: Option<String>,
    pub lsp_manager: Option<Arc<dyn ToolLspManager>>,
}

/// 按固定顺序组装内置工具，不包含管线策略或权限判断。
///
/// 顺序：`read`、`glob`、`grep`、`edit`、`write`、`todo`、平台 Shell、`web_fetch`、`web_search`、
/// 可选的 `lsp_definition`/`lsp_references`/`lsp_diagnostics`/`lsp_rename`、可选的 `task`。
pub fn create_builtin_tools(options: BuiltinToolOptions) -> Vec<Arc<dyn Tool>> {
    let BuiltinToolOptions {
        shell_path,
        platform,
        env,
        timeout_ms,
        task_runner,
        proxy_mode,
        http_proxy,
        lsp_manager,
    } = options;
    let shell = ShellTool::for_platform(ShellToolOptions {
        shell_path,
        platform,
        env: env.clone(),
        timeout_ms,
    });
    let web_options = WebFetchOptions {
        proxy_mode,
        http_proxy,
        env,
        ..WebFetchOptions::default()
    };
    let mut tools: Vec<Arc<dyn Tool>> = vec![
        Arc::new(ReadTool::new()),
        Arc::new(GlobTool::new()),
        Arc::new(GrepTool::new()),
        Arc::new(EditTool::new()),
        Arc::new(WriteTool::new()),
        Arc::new(TodoTool::new()),
        Arc::new(shell),
        Arc::new(WebFetchTool::new(web_options.clone())),
        Arc::new(WebSearchTool::new(web_options)),
    ];
    if let Some(manager) = lsp_manager {
        tools.extend(create_lsp_tools(manager));
    }
    if let Some(runner) = task_runner {
        tools.push(Arc::new(TaskTool::from_runner(runner)));
    }
    tools
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use serde_json::{Value, json};

    use super::*;
    use crate::tools::builtins::LspDocumentContext as ToolLspDocumentContext;
    use crate::tools::{ToolContext, ToolError, ToolFuture, ToolResult};

    struct FakeLspManager;

    impl ToolLspManager for FakeLspManager {
        fn max_results(&self) -> usize {
            5
        }

        fn for_file<'a>(
            &'a self,
            file_path: &'a str,
        ) -> ToolFuture<'a, Result<ToolLspDocumentContext, String>> {
            Box::pin(async move { Err(format!("unused LSP manager: {file_path}")) })
        }
    }

    fn tool_names(tools: &[Arc<dyn Tool>]) -> Vec<String> {
        tools.iter().map(|tool| tool.name().to_owned()).collect()
    }

    fn base_names(shell: &str) -> Vec<String> {
        [
            "read",
            "glob",
            "grep",
            "edit",
            "write",
            "todo",
            shell,
            "web_fetch",
            "web_search",
        ]
        .into_iter()
        .map(str::to_owned)
        .collect()
    }

    fn with_suffix(shell: &str, suffix: &[&str]) -> Vec<String> {
        let mut names = base_names(shell);
        names.extend(suffix.iter().map(|name| (*name).to_owned()));
        names
    }

    #[test]
    fn assembles_base_tools_in_fixed_order_and_forwards_shell_options() {
        let windows = create_builtin_tools(BuiltinToolOptions {
            platform: Some("win32".to_owned()),
            ..BuiltinToolOptions::default()
        });
        assert_eq!(tool_names(&windows), base_names("powershell"));

        let linux = create_builtin_tools(BuiltinToolOptions {
            platform: Some("linux".to_owned()),
            ..BuiltinToolOptions::default()
        });
        assert_eq!(tool_names(&linux), base_names("bash"));

        let env_override = create_builtin_tools(BuiltinToolOptions {
            platform: Some("win32".to_owned()),
            env: Some(HashMap::from([(
                "MOROS_SHELL".to_owned(),
                r"C:\Program Files\Git\bin\bash.exe".to_owned(),
            )])),
            ..BuiltinToolOptions::default()
        });
        assert_eq!(tool_names(&env_override), base_names("bash"));

        let explicit_shell = create_builtin_tools(BuiltinToolOptions {
            platform: Some("linux".to_owned()),
            shell_path: Some("pwsh".to_owned()),
            timeout_ms: Some(5_000),
            proxy_mode: Some(ProxyMode::Manual),
            http_proxy: Some("http://127.0.0.1:8080".to_owned()),
            ..BuiltinToolOptions::default()
        });
        assert_eq!(tool_names(&explicit_shell), base_names("powershell"));
    }

    #[tokio::test]
    async fn appends_lsp_and_task_tools_only_when_provided() {
        let with_lsp = create_builtin_tools(BuiltinToolOptions {
            platform: Some("linux".to_owned()),
            lsp_manager: Some(Arc::new(FakeLspManager)),
            ..BuiltinToolOptions::default()
        });
        assert_eq!(
            tool_names(&with_lsp),
            with_suffix(
                "bash",
                &[
                    "lsp_definition",
                    "lsp_references",
                    "lsp_diagnostics",
                    "lsp_rename"
                ]
            )
        );

        let calls = Arc::new(Mutex::new(Vec::new()));
        let recorded = Arc::clone(&calls);
        let runner: TaskRunner = Arc::new(move |task, context| {
            let recorded = Arc::clone(&recorded);
            Box::pin(async move {
                recorded.lock().unwrap().push((task, context.session_id));
                Ok(ToolResult::text("subagent done"))
            })
        });
        let with_task_only = create_builtin_tools(BuiltinToolOptions {
            platform: Some("linux".to_owned()),
            task_runner: Some(Arc::clone(&runner)),
            ..BuiltinToolOptions::default()
        });
        assert_eq!(tool_names(&with_task_only), with_suffix("bash", &["task"]));

        let with_both = create_builtin_tools(BuiltinToolOptions {
            platform: Some("linux".to_owned()),
            lsp_manager: Some(Arc::new(FakeLspManager)),
            task_runner: Some(runner),
            ..BuiltinToolOptions::default()
        });
        assert_eq!(
            tool_names(&with_both),
            with_suffix(
                "bash",
                &[
                    "lsp_definition",
                    "lsp_references",
                    "lsp_diagnostics",
                    "lsp_rename",
                    "task"
                ]
            )
        );

        let task_tool = with_both
            .iter()
            .find(|tool| tool.name() == "task")
            .expect("task tool is assembled");
        let arguments: Value = json!({"task": "调研并实现"});
        let arguments = arguments.as_object().unwrap().clone();
        let context = ToolContext::new("session-42", "/tmp/project");
        let result = task_tool
            .execute(arguments, &context)
            .await
            .map_err(|error: ToolError| error.message)
            .expect("task executes");
        assert_eq!(result.content, "subagent done");
        assert_eq!(
            calls.lock().unwrap().as_slice(),
            &[("调研并实现".to_owned(), "session-42".to_owned())]
        );
    }
}
