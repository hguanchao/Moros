//! 内置工具实现：一个工具一个文件，装配顺序由 `tools::builtin` 统一管理。

pub mod ask_user;
pub mod background_task;
pub mod bash;
pub mod edit;
pub mod glob;
pub mod grep;
mod log_ring;
pub mod lsp;
pub mod memory;
pub mod plan;
pub mod read;
pub mod skill;
pub mod spec;
pub mod subagent_task;
pub mod task;
pub mod todo;
pub mod web_fetch;
pub mod web_search;
pub mod write;

pub use ask_user::{
    AskUserTool, QuestionAnswer, QuestionItem, QuestionOption, QuestionOutcome, QuestionRequest,
    QuestionResult, RequestUserInput,
};
pub use background_task::{
    BackgroundTaskFinished, BackgroundTaskLogs, BackgroundTaskManager,
    BackgroundTaskManagerOptions, BackgroundTaskOptions, BackgroundTaskStarted,
    BackgroundTaskStatus, BackgroundTaskSummary, create_background_task_tools,
};
pub use bash::{ShellKind, ShellTool, ShellToolOptions, create_shell_arguments};
pub use edit::EditTool;
pub use glob::GlobTool;
pub use grep::GrepTool;
pub use lsp::{
    LspClient, LspDiagnostic, LspDiagnosticCode, LspDocumentChange, LspDocumentContext,
    LspLocation, LspManager, LspPosition, LspRange, LspTextDocumentIdentifier, LspTextEdit,
    LspWorkspaceEdit, create_lsp_tools, from_lsp_uri, to_lsp_uri,
};
pub use memory::create_memory_tools;
pub use plan::PlanTool;
pub use read::ReadTool;
pub use skill::{SkillBodyReader, SkillScope, SkillSummary, SkillTool};
pub use spec::{SpecStage, SpecTool};
pub use subagent_task::{
    SubagentLog, SubagentRunInput, SubagentRunResult, SubagentTaskFinished, SubagentTaskLogs,
    SubagentTaskManager, SubagentTaskManagerOptions, SubagentTaskStarted, SubagentTaskStatus,
    SubagentTaskSummary, create_subagent_task_tools,
};
pub use task::{TaskRunner, TaskTool};
pub use todo::TodoTool;
pub use web_fetch::{
    FetchedPage, LookupHost, WebFetchOptions, WebFetchTool, assert_public_destination,
    body_to_text, fetch_with_guards, is_private_address, resolve_proxy_url,
};
pub use web_search::{SearchResult, WebSearchTool, parse_web_search_results};
pub use write::WriteTool;
