//! 命令风险分级：给审批闸门提供「该不该打断使用者」的确定性依据（原 `packages/core/src/harness/risk.ts`）。
//!
//! 这里不用模型，只做规则判定——auto 档的意义是省掉重复确认，不是把判断力外包给
//! 另一个概率模型。分级口径只有一件事：这条命令**最坏能造成什么后果**。
//!
//! - low：只读、构建、测试、版本探测，以及工作区内的仓库脚本；错了也能重跑。
//! - medium：工作区内的可回滚写入（新建、复制、格式化、git 提交）；有快照兜底。
//! - high：越过工作区边界、联网、提权、装包、执行内联代码、破坏性动作，以及**认不出来**的命令。
//!
//! 规则表按「先特殊、后一般」排列：版本探测最先，然后是各类 high，再 medium，
//! 最后 low；第一个命中的规则决定这一段的风险。规则内容与顺序 1:1 对齐原 TS。

use crate::events::Risk;

use super::command_text::{split_command_segments, tokenize_command_segment};

/// 命令风险分级（复用事件 schema 的 `low`/`medium`/`high` 枚举）。
pub type RiskLevel = Risk;

/// 风险分级结果：等级 + 命中规则稳定标识。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RiskAssessment {
    pub level: Risk,
    /// 命中规则的稳定标识；写进审批事件，事后能解释「为什么问这一下」。
    pub rule: &'static str,
}

/// 没有命令文本的工具（写文件等）按中风险处理：写入由快照与路径沙箱兜底。
pub const FILE_TOOL_RISK: RiskAssessment = RiskAssessment {
    level: Risk::Medium,
    rule: "file-write",
};

/// auto 档可以静默放行的等级；high 一律转人工审批。
pub fn is_auto_approved(level: Risk) -> bool {
    level != Risk::High
}

const INTERPRETERS: &[&str] = &[
    "bash",
    "sh",
    "zsh",
    "dash",
    "ksh",
    "fish",
    "cmd",
    "powershell",
    "pwsh",
    "node",
    "deno",
    "bun",
    "python",
    "python3",
    "py",
    "perl",
    "ruby",
    "php",
    "lua",
    "rscript",
];

/// 解释器的「内联代码」开关：命令文本从参数里拼出来，规则看不住真正要跑的东西。
const INLINE_FLAGS: &[&str] = &[
    "-c",
    "-e",
    "--eval",
    "-enc",
    "-encodedcommand",
    "-command",
    "/c",
    "/k",
    "-exec",
    "-r",
];

/// 短开关可以合并（`bash -lc`、`python -uc`），只看首尾会漏判，因此按字母判断。
const SHELL_INTERPRETERS: &[&str] = &["bash", "sh", "zsh", "dash", "ksh", "fish", "cmd"];
const JS_RUNTIMES: &[&str] = &["node", "deno", "bun"];

const VERSION_FLAGS: &[&str] = &["--version", "-v", "version", "-version"];

const PRIVILEGE: &[&str] = &["sudo", "doas", "runas", "su", "pkexec"];

const NETWORK: &[&str] = &[
    "curl",
    "wget",
    "nc",
    "ncat",
    "netcat",
    "ftp",
    "sftp",
    "telnet",
    "ssh",
    "scp",
    "invoke-webrequest",
    "invoke-restmethod",
    "iwr",
    "irm",
    "start-bitstransfer",
    "test-netconnection",
    "test-connection",
];

const DESTRUCTIVE: &[&str] = &[
    "rm",
    "del",
    "erase",
    "rmdir",
    "rd",
    "shred",
    "remove-item",
    "clear-content",
    "clear-item",
    "format-volume",
];

/// 工作区之外的系统级入口：容器、集群、云、数据库、代码托管。
const INFRA: &[&str] = &[
    "docker",
    "podman",
    "nerdctl",
    "kubectl",
    "helm",
    "kustomize",
    "terraform",
    "tofu",
    "pulumi",
    "aws",
    "gcloud",
    "az",
    "firebase",
    "vercel",
    "netlify",
    "heroku",
    "railway",
    "fly",
    "flyctl",
    "gh",
    "psql",
    "mysql",
    "mariadb",
    "mongosh",
    "mongo",
    "redis-cli",
    "sqlite3",
    "minikube",
    "kind",
];

const PACKAGE_SCRIPT_HEADS: &[&str] = &["npm", "pnpm", "yarn", "bun"];
const PACKAGE_INSTALL_SUBS: &[&str] = &[
    "install",
    "i",
    "add",
    "ci",
    "update",
    "upgrade",
    "publish",
    "link",
    "unlink",
    "remove",
    "uninstall",
    "dedupe",
    "prune",
];
const PACKAGE_SCRIPT_SUBS: &[&str] = &["run", "run-script", "test", "t", "start"];

/// 下载即执行：包内容不经过任何审查。
const DOWNLOAD_RUNNERS: &[&str] = &["npx", "pnpx", "bunx", "dlx", "uvx"];

const PYTHON_INSTALLERS: &[&str] = &["pip", "pip3", "uv", "poetry", "conda", "mamba"];
const PYTHON_INSTALL_ARGS: &[&str] = &["install", "add", "sync", "update", "uninstall", "download"];

const SYSTEM_INSTALLERS: &[&str] = &[
    "apt", "apt-get", "dnf", "yum", "apk", "pacman", "zypper", "brew", "choco", "winget", "scoop",
    "snap",
];

const GIT_DESTRUCTIVE: &[&str] = &[
    "clean",
    "rebase",
    "filter-branch",
    "filter-repo",
    "push",
    "rm",
];
const GIT_WRITE: &[&str] = &[
    "add",
    "commit",
    "merge",
    "tag",
    "switch",
    "checkout",
    "stash",
    "restore",
    "fetch",
    "pull",
    "config",
    "init",
    "worktree",
    "cherry-pick",
    "mv",
    "am",
    "apply",
    "notes",
];
const GIT_READ: &[&str] = &[
    "status",
    "diff",
    "log",
    "show",
    "branch",
    "remote",
    "blame",
    "rev-parse",
    "describe",
    "ls-files",
    "shortlog",
    "grep",
    "help",
    "version",
    "whatchanged",
    "reflog",
];

const MUTATORS: &[&str] = &[
    "mkdir",
    "md",
    "touch",
    "cp",
    "copy",
    "mv",
    "move",
    "ln",
    "mklink",
    "tee",
    "chmod",
    "chown",
    "chgrp",
    "rename",
    "rsync",
    "new-item",
    "copy-item",
    "move-item",
    "rename-item",
    "set-content",
    "add-content",
    "out-file",
    "set-item",
    "set-itemproperty",
    "new-itemproperty",
];

const NAVIGATION: &[&str] = &[
    "cd", "chdir", "pushd", "popd", "clear", "cls", "exit", "true", "false",
];

const READ_ONLY: &[&str] = &[
    "ls",
    "dir",
    "cat",
    "type",
    "head",
    "tail",
    "less",
    "more",
    "pwd",
    "echo",
    "printf",
    "which",
    "where",
    "whoami",
    "date",
    "uname",
    "env",
    "printenv",
    "stat",
    "file",
    "du",
    "df",
    "find",
    "fd",
    "rg",
    "grep",
    "egrep",
    "fgrep",
    "sed",
    "awk",
    "jq",
    "sort",
    "uniq",
    "wc",
    "cut",
    "basename",
    "dirname",
    "realpath",
    "readlink",
    "tree",
    "hostname",
    "get-childitem",
    "gci",
    "get-content",
    "gc",
    "get-location",
    "gl",
    "select-string",
    "sls",
    "get-item",
    "gi",
    "get-command",
    "gcm",
    "test-path",
    "resolve-path",
    "write-output",
    "write-host",
    "get-date",
    "get-process",
    "measure-object",
    "compare-object",
];

const BUILD_HEADS: &[&str] = &[
    "make",
    "gmake",
    "pytest",
    "tox",
    "nox",
    "ruff",
    "mypy",
    "pyright",
    "tsc",
    "eslint",
    "prettier",
    "black",
    "isort",
    "gofmt",
    "golangci-lint",
    "mvn",
    "gradle",
];

const BUILD_SUB_HEADS: &[&str] = &["cargo", "go", "dotnet", "deno"];
const BUILD_SUBS: &[&str] = &[
    "build", "test", "check", "vet", "clippy", "fmt", "run", "bench", "doc", "pack",
];

const SCRIPT_SUFFIXES: &[&str] = &[".exe", ".cmd", ".bat", ".com", ".ps1", ".sh"];

/// 评估一条命令的风险等级：整条命令取各段中最高的一级，同等级保留最早命中的段。
///
/// 原 TS 把初始最坏值设为 `low/no-command` 且只在严格更高时替换，导致全为 low 的命令
/// 也始终报告 `no-command`（审批卡会显示「无命令」）。这里改为由首个非空段初始化最坏值：
/// 等级判定与原实现完全一致，同时 low 命令也能保留实际的命中规则。
pub fn assess_command_risk(command: &str) -> RiskAssessment {
    let mut worst: Option<RiskAssessment> = None;
    for segment in split_command_segments(command) {
        let tokens = tokenize_command_segment(&segment);
        if tokens.is_empty() {
            continue;
        }
        let assessment = assess_segment(&tokens);
        worst = Some(match worst {
            Some(current) if severity(assessment.level) <= severity(current.level) => current,
            _ => assessment,
        });
    }
    worst.unwrap_or(RiskAssessment {
        level: Risk::Low,
        rule: "no-command",
    })
}

fn severity(level: Risk) -> u8 {
    match level {
        Risk::Low => 1,
        Risk::Medium => 2,
        Risk::High => 3,
    }
}

const fn assessment(level: Risk, rule: &'static str) -> RiskAssessment {
    RiskAssessment { level, rule }
}

fn assess_segment(tokens: &[String]) -> RiskAssessment {
    let head = command_name(tokens.first().map(String::as_str).unwrap_or(""));
    let args: Vec<String> = tokens
        .iter()
        .skip(1)
        .map(|token| token.to_lowercase())
        .collect();
    let sub = args.first().map(String::as_str).unwrap_or("");

    if args.len() == 1 && has(VERSION_FLAGS, args[0].as_str()) {
        return assessment(Risk::Low, "version-probe");
    }
    if has(INTERPRETERS, &head) && is_inline_invocation(&head, &args) {
        return assessment(Risk::High, "interpreter-inline");
    }
    if has(PRIVILEGE, &head) {
        return assessment(Risk::High, "privilege-escalation");
    }
    if has(NETWORK, &head) {
        return assessment(Risk::High, "network-egress");
    }
    if has(DESTRUCTIVE, &head) {
        return assessment(Risk::High, "destructive-command");
    }
    if has(INFRA, &head) {
        return assessment(Risk::High, "infra-control");
    }
    if has(DOWNLOAD_RUNNERS, &head) {
        return assessment(Risk::High, "download-and-run");
    }
    let package_install = if has(PACKAGE_SCRIPT_HEADS, &head) {
        has(PACKAGE_INSTALL_SUBS, sub)
    } else if has(PYTHON_INSTALLERS, &head) {
        args.iter()
            .any(|arg| has(PYTHON_INSTALL_ARGS, arg.as_str()))
    } else if has(SYSTEM_INSTALLERS, &head) {
        true
    } else if head == "cargo" || head == "go" {
        sub == "install"
    } else if head == "gem" {
        sub == "install" || sub == "update"
    } else if head == "composer" {
        matches!(sub, "require" | "install" | "update")
    } else if head == "dotnet" {
        sub == "add"
    } else {
        false
    };
    if package_install {
        return assessment(Risk::High, "package-install");
    }
    if head == "git" && (has(GIT_DESTRUCTIVE, sub) || (sub == "reset" && has_flag(&args, "--hard")))
    {
        return assessment(Risk::High, "git-destructive");
    }
    if has(MUTATORS, &head)
        || (head == "sed" && (has_flag(&args, "-i") || has_flag(&args, "--in-place")))
        || (matches!(head.as_str(), "prettier" | "eslint" | "ruff")
            && (has_flag(&args, "--write") || has_flag(&args, "--fix")))
        || (head == "black" && !has_flag(&args, "--check"))
    {
        return assessment(Risk::Medium, "workspace-mutation");
    }
    if head == "git" && has(GIT_WRITE, sub) {
        return assessment(Risk::Medium, "git-write");
    }
    if head == "git" && has(GIT_READ, sub) {
        return assessment(Risk::Low, "git-read");
    }
    if head == "git" {
        return assessment(Risk::Medium, "git-other");
    }
    if has(NAVIGATION, &head) {
        return assessment(Risk::Low, "navigation");
    }
    if has(READ_ONLY, &head) {
        return assessment(Risk::Low, "read-only");
    }
    if has(BUILD_HEADS, &head)
        || (has(BUILD_SUB_HEADS, &head) && has(BUILD_SUBS, sub))
        || (has(PACKAGE_SCRIPT_HEADS, &head) && has(PACKAGE_SCRIPT_SUBS, sub))
    {
        return assessment(Risk::Low, "build-test");
    }
    if has(INTERPRETERS, &head) {
        return assessment(Risk::Low, "repo-script");
    }
    assessment(Risk::High, "unknown-command")
}

/// 判断解释器是否在执行内联代码（含 `-lc`、`-uc`、`-pe` 这类合并短开关）。
fn is_inline_invocation(head: &str, args: &[String]) -> bool {
    args.iter().any(|arg| {
        if has(INLINE_FLAGS, arg) {
            return true;
        }
        if arg.starts_with("--") {
            return arg == "--eval" || arg == "--print";
        }
        if !arg.starts_with('-') || arg.len() < 2 {
            return false;
        }
        let letters = &arg[1..];
        // 只认纯字母的短开关：`-W=error`、`-Dfoo=bar` 之类带值的开关不在此列
        if letters.is_empty() || !letters.bytes().all(|byte| byte.is_ascii_alphabetic()) {
            return false;
        }
        let lower = letters.to_ascii_lowercase();
        if has(SHELL_INTERPRETERS, head) || matches!(head, "python" | "python3" | "py") {
            return lower.contains('c');
        }
        if has(JS_RUNTIMES, head) {
            return lower.contains('e') || lower.contains('p');
        }
        lower.contains('e')
    })
}

/// 取可执行文件名：去掉目录前缀与 Windows 脚本后缀，避免 `C:\Windows\System32\curl.exe` 漏判。
pub(crate) fn command_name(token: &str) -> String {
    let base = token.rsplit(['\\', '/']).next().unwrap_or(token);
    let mut name = base.to_lowercase();
    for suffix in SCRIPT_SUFFIXES.iter().copied() {
        if name.ends_with(suffix) {
            name.truncate(name.len() - suffix.len());
            break;
        }
    }
    name
}

fn has(set: &[&str], value: &str) -> bool {
    set.contains(&value)
}

fn has_flag(args: &[String], flag: &str) -> bool {
    args.iter().any(|arg| arg.as_str() == flag)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn command_name_strips_directories_and_one_script_suffix() {
        assert_eq!(command_name("curl"), "curl");
        assert_eq!(command_name(r"C:\Windows\System32\curl.exe"), "curl");
        assert_eq!(command_name("/usr/bin/GIT.CMD"), "git");
        assert_eq!(command_name("scripts/run.ps1"), "run");
        assert_eq!(command_name("tool.exe.bak"), "tool.exe.bak");
        assert_eq!(command_name("dir/"), "");
    }

    #[test]
    fn inline_invocation_handles_combined_flags_and_value_flags() {
        let args = |values: &[&str]| -> Vec<String> {
            values.iter().map(|value| (*value).to_owned()).collect()
        };
        assert!(is_inline_invocation("bash", &args(&["-lc"])));
        assert!(is_inline_invocation("python", &args(&["-uc"])));
        assert!(is_inline_invocation("node", &args(&["-p"])));
        assert!(is_inline_invocation("node", &args(&["--print"])));
        assert!(is_inline_invocation(
            "powershell",
            &args(&["-encodedcommand"])
        ));
        assert!(!is_inline_invocation("bash", &args(&["-x"])));
        assert!(!is_inline_invocation("python", &args(&["-w=error"])));
        assert!(!is_inline_invocation("node", &args(&["--check"])));
        assert!(!is_inline_invocation("node", &args(&["script.js"])));
    }

    #[test]
    fn file_tool_risk_is_medium_and_auto_approved() {
        assert_eq!(FILE_TOOL_RISK.level, Risk::Medium);
        assert_eq!(FILE_TOOL_RISK.rule, "file-write");
        assert!(is_auto_approved(FILE_TOOL_RISK.level));
    }
}
