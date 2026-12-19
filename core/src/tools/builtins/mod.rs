//! 内置工具实现：一个工具一个文件，装配顺序由 `tools::builtin` 统一管理。

pub mod bash;
pub mod edit;
pub mod glob;
pub mod grep;
pub mod read;
pub mod todo;
pub mod write;

pub use bash::{ShellKind, ShellTool, ShellToolOptions, create_shell_arguments};
pub use edit::EditTool;
pub use glob::GlobTool;
pub use grep::GrepTool;
pub use read::ReadTool;
pub use todo::TodoTool;
pub use write::WriteTool;
