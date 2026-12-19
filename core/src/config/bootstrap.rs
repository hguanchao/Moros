//! 首次运行时的配置骨架（对应原 `config/bootstrap.ts`）。
//!
//! 这是**便利设施，不是启动前置条件**：配置加载本来就容忍两个文件都不存在。创建它们
//! 只是给使用者一个可见的落点和格式示例，免得第一次打开要猜文件长什么样。
//! 全程 best-effort——已存在绝不覆盖，写不进去也不抛，绝不因为初始化失败挡住界面。
//!
//! 不写任何密钥；`apiKey` 留在示例里是空串，真实凭据由使用者自己填或走环境变量。

use std::io;
use std::path::{Path, PathBuf};

use tokio::fs;
use tokio::io::AsyncWriteExt;

use crate::support::fs_error::is_exists;

/// 空注册表；schema 是 strict 的，不能塞注释字段。
const PROVIDERS_SKELETON: &str = "{\n  \"providers\": {}\n}\n";

const CONFIG_TEMPLATE: &str = r##"# Moros Harness global configuration
#
# 1. Add a provider to ~/.moros/providers.json, for example:
#
#    {
#      "providers": {
#        "local": {
#          "api": "chat-completions",
#          "baseUrl": "http://localhost:11434/v1",
#          "apiKey": "",
#          "models": [
#            { "id": "qwen2.5", "maxTokens": 8192, "reasoning": false, "input": ["text"] }
#          ]
#        }
#      }
#    }
#
# 2. Uncomment these two lines and use the provider name / model id above.
#
# provider = "local"
# model = "qwen2.5"
#
# approval = "ask"          # ask | auto | yolo
# reasoning_effort = "off"  # off | minimal | low | medium | high | xhigh | max
#
# Auxiliary models accept "model" or "provider/model", e.g. "qwen2.5" or "local/qwen2.5".
# Both default to the model above.
# compact_model = "qwen2.5"  # context summarization
# review_model = "qwen2.5"   # high-risk review in auto mode
#
# [ui]
# work_step_detail = "standard"   # minimal | standard | detailed | full
#
# MCP servers live here, in the user-level config only. A project config cannot add
# or replace them: MCP decides which local process starts.
#
# [mcp_servers.filesystem]
# command = "npx"
# args = ["-y", "@modelcontextprotocol/server-filesystem", "."]
# timeout = 60
# disabled = false
#
# [mcp_servers.docs]
# url = "https://example.com/mcp"
# headers = { Authorization = "Bearer ${DOCS_TOKEN}" }
"##;

const SKELETON_FILES: [(&str, &str); 2] = [
    ("providers.json", PROVIDERS_SKELETON),
    ("config.toml", CONFIG_TEMPLATE),
];

/// 初始化结果：`created` 是本次真正新建的文件；`errors` 是 best-effort 失败的原因。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BootstrapResult {
    /// 本次真正新建的文件路径。
    pub created: Vec<PathBuf>,
    /// best-effort 失败原因。
    pub errors: Vec<String>,
}

/// 幂等地创建 `<home_dir>/.moros/providers.json` 与 `<home_dir>/.moros/config.toml`。
///
/// 用排他写（`create_new`）保证并发启动或已有配置时都不覆盖；文件已存在是最常见的正常路径。
pub async fn ensure_config_files(home_dir: &Path) -> BootstrapResult {
    let mut result = BootstrapResult::default();
    let dir = home_dir.join(".moros");
    if let Err(error) = fs::create_dir_all(&dir).await {
        // 目录建不了时下面两次写也必然失败，统一在结果里返回，不阻断启动。
        result
            .errors
            .push(format!("Cannot create {}: {error}", dir.display()));
        return result;
    }

    for (name, content) in SKELETON_FILES {
        let path = dir.join(name);
        match write_new_file(&path, content).await {
            Ok(()) => result.created.push(path),
            Err(error) if is_exists(&error) => {}
            Err(error) => result
                .errors
                .push(format!("Cannot create {}: {error}", path.display())),
        }
    }
    result
}

async fn write_new_file(path: &Path, content: &str) -> io::Result<()> {
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
        .await?;
    file.write_all(content.as_bytes()).await
}
