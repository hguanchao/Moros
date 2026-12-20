use moros_core::harness::{ApprovalScope, approval_scope, is_shell_tool};
use serde_json::{Value, json};

fn shell(command: &str) -> ApprovalScope {
    approval_scope("bash", &json!({ "command": command }))
}

fn assert_shell_scope(command: &str, key: &str, label: &str) {
    assert_eq!(
        shell(command),
        ApprovalScope {
            key: key.to_owned(),
            label: label.to_owned(),
        },
        "command: {command}"
    );
}

#[test]
fn is_shell_tool_matches_the_original_contract() {
    assert!(is_shell_tool("bash"));
    assert!(is_shell_tool("powershell"));
    assert!(is_shell_tool("background_start"));

    for tool in [
        "background_send",
        "background_stop",
        "write",
        "edit",
        "read",
        "Bash",
        "",
    ] {
        assert!(
            !is_shell_tool(tool),
            "tool should not be a shell tool: {tool}"
        );
    }
}

#[test]
fn non_shell_tools_and_missing_or_invalid_commands_fall_back_to_tool_name() {
    let cases = [
        ("write", json!({ "path": "a.txt" })),
        ("edit", json!({ "path": "a.txt" })),
        ("read", Value::Null),
        ("read", json!(["not", "an", "object"])),
        ("background_start", json!({})),
        ("background_start", json!({ "command": null })),
        ("background_start", json!({ "command": 42 })),
        ("bash", Value::Null),
        ("bash", json!("ls")),
        ("bash", json!(["ls"])),
        ("bash", json!({})),
        ("bash", json!({ "command": null })),
        ("bash", json!({ "command": 7 })),
        ("bash", json!({ "command": "" })),
        ("bash", json!({ "command": " \t\n" })),
        ("bash", json!({ "command": "\u{feff}\u{00a0}" })),
        ("powershell", json!({ "command": "   " })),
    ];

    for (tool, args) in cases {
        assert_eq!(
            approval_scope(tool, &args),
            ApprovalScope {
                key: tool.to_owned(),
                label: tool.to_owned(),
            },
            "tool: {tool}, args: {args}"
        );
    }
}

#[test]
fn original_ts_long_command_truncates_label_but_keeps_full_key() {
    let head = format!("long-command {}", "x".repeat(60));
    let left = shell(&format!("{head}-a"));
    let right = shell(&format!("{head}-b"));

    assert_eq!(left.label, right.label);
    assert!(left.label.ends_with('…'));
    assert_eq!(left.label.chars().count(), 48);
    assert_ne!(left.key, right.key);
    assert!(left.key.ends_with("-a"));
    assert!(right.key.ends_with("-b"));
}

#[test]
fn simple_shell_commands_keep_prefix_label_case_and_lowercase_key() {
    assert_shell_scope("git status", "bash:git status", "git status");
    assert_shell_scope("Git Status", "bash:git status", "Git Status");
    assert_shell_scope("echo hello world", "bash:echo hello", "echo hello");

    assert_eq!(
        approval_scope("powershell", &json!({ "command": "Get-ChildItem" })),
        ApprovalScope {
            key: "powershell:get-childitem".to_owned(),
            label: "Get-ChildItem".to_owned(),
        }
    );
    assert_eq!(
        approval_scope("background_start", &json!({ "command": "npm test" })),
        ApprovalScope {
            key: "background_start:npm test".to_owned(),
            label: "npm test".to_owned(),
        }
    );
    // taskId is only meaningful for background_send / background_stop.
    assert_eq!(
        approval_scope(
            "background_start",
            &json!({ "command": "git status", "taskId": "ignored" })
        ),
        ApprovalScope {
            key: "background_start:git status".to_owned(),
            label: "git status".to_owned(),
        }
    );
}

#[test]
fn cd_pushd_leading_markers_and_env_assignments_are_skipped() {
    assert_shell_scope("cd sub && git status", "bash:git status", "git status");
    assert_shell_scope("pushd sub; npm test", "bash:npm test", "npm test");
    assert_shell_scope(". ./script.sh", "bash:./script.sh", "./script.sh");
    assert_shell_scope("& git status", "bash:git status", "git status");
    assert_shell_scope("FOO=bar git status", "bash:git status", "git status");
    assert_shell_scope("FOO=bar BAZ=1 npm test", "bash:npm test", "npm test");

    // 全是跳目录/赋值时没有动作段：整条命令兜底，不退化为大家具名（否则会放行整个 shell 工具）。
    assert_shell_scope("cd sub", "bash:cd sub", "cd sub");
    assert_shell_scope(
        "cd sub && pushd other",
        "bash:cd sub && pushd other",
        "cd sub && pushd other",
    );
    assert_shell_scope("FOO=bar", "bash:foo=bar", "FOO=bar");
    assert_shell_scope("FOO=bar cd sub", "bash:foo=bar cd sub", "FOO=bar cd sub");

    // 环境变量赋值不影响执行载体识别：仍然固定整条命令。
    assert_shell_scope(
        "FOO=bar bash -c \"echo hi\"",
        "bash:foo=bar bash -c \"echo hi\"",
        "FOO=bar bash -c \"echo hi\"",
    );
}

#[test]
fn compound_and_multiline_commands_use_the_full_command() {
    let benign = shell("echo ok");
    let risky = shell("echo ok && rm -rf /");
    assert_ne!(benign.key, risky.key);
    assert_shell_scope(
        "echo ok && rm -rf /",
        "bash:echo ok && rm -rf /",
        "echo ok && rm -rf /",
    );
    assert_shell_scope(
        "echo ok; echo ok",
        "bash:echo ok; echo ok",
        "echo ok; echo ok",
    );
    assert_shell_scope(
        "make test | tee log",
        "bash:make test | tee log",
        "make test | tee log",
    );
    assert_shell_scope(
        "echo one\necho two",
        "bash:echo one\necho two",
        "echo one\necho two",
    );
    assert_shell_scope(
        "cd sub && npm test && rm -rf dist",
        "bash:cd sub && npm test && rm -rf dist",
        "cd sub && npm test && rm -rf dist",
    );
    assert_shell_scope(
        "git status && git status",
        "bash:git status && git status",
        "git status && git status",
    );
    assert_shell_scope(
        "echo ok --flag && echo ok",
        "bash:echo ok --flag && echo ok",
        "echo ok --flag && echo ok",
    );
}

#[test]
fn quoted_separators_never_collide_with_real_compound_commands() {
    let quoted = shell("echo 'a && b'");
    let compound = shell("echo a && b");
    assert_shell_scope("echo 'a && b'", "bash:echo 'a && b'", "echo 'a && b'");
    assert_shell_scope("echo a && b", "bash:echo a && b", "echo a && b");
    assert_ne!(quoted.key, compound.key);

    let no_space_quoted = shell("echo 'a&&b'");
    let no_space_compound = shell("echo a&&b");
    assert_shell_scope("echo 'a&&b'", "bash:echo 'a&&b'", "echo 'a&&b'");
    assert_shell_scope("echo a&&b", "bash:echo a&&b", "echo a&&b");
    assert_ne!(no_space_quoted.key, no_space_compound.key);

    assert_shell_scope("echo 'a; b'", "bash:echo 'a; b'", "echo 'a; b'");
    assert_shell_scope("echo a; b", "bash:echo a; b", "echo a; b");
    assert_ne!(shell("echo 'a; b'").key, shell("echo a; b").key);
}

#[test]
fn unparsed_shell_constructs_and_quoted_ambiguity_use_the_full_command() {
    assert_shell_scope("echo $(date)", "bash:echo $(date)", "echo $(date)");
    assert_shell_scope("echo `date`", "bash:echo `date`", "echo `date`");
    assert_shell_scope(
        "diff <(ls a) <(ls b)",
        "bash:diff <(ls a) <(ls b)",
        "diff <(ls a) <(ls b)",
    );
    assert_shell_scope("tee >(cat)", "bash:tee >(cat)", "tee >(cat)");

    let quoted_substitution = shell("echo \"$(date)\"");
    let raw_substitution = shell("echo $(date)");
    assert_shell_scope(
        "echo \"$(date)\"",
        "bash:echo \"$(date)\"",
        "echo \"$(date)\"",
    );
    assert_ne!(quoted_substitution.key, raw_substitution.key);

    // 引号内有空白/分隔符的 token 若进入前缀，会与整条命令的原文混淆；改为整条兜底。
    assert_shell_scope(
        "echo \"hello world\"",
        "bash:echo \"hello world\"",
        "echo \"hello world\"",
    );
    // 前缀之外的参数带空白不受影响（不进入 scope 文本）。
    assert_shell_scope("git commit -m fix", "bash:git commit -m", "git commit -m");
    assert_shell_scope(
        "git commit -m \"fix bug\"",
        "bash:git commit -m",
        "git commit -m",
    );
}

#[test]
fn exec_vehicles_are_pinned_to_the_full_command() {
    let benign = shell("bash -c \"echo hi\"");
    let risky = shell("bash -c \"rm -rf /\"");
    assert_ne!(benign.key, risky.key);
    assert_shell_scope(
        "bash -c \"echo hi\"",
        "bash:bash -c \"echo hi\"",
        "bash -c \"echo hi\"",
    );
    assert_shell_scope(
        "/bin/BASH.EXE -c 'echo hi'",
        "bash:/bin/bash.exe -c 'echo hi'",
        "/bin/BASH.EXE -c 'echo hi'",
    );
    assert_shell_scope(
        "python3.12 script.py --flag",
        "bash:python3.12 script.py --flag",
        "python3.12 script.py --flag",
    );
    assert_shell_scope(
        "python3.13t -c pass",
        "bash:python3.13t -c pass",
        "python3.13t -c pass",
    );
    assert_shell_scope(
        "node -e 'console.log(1)'",
        "bash:node -e 'console.log(1)'",
        "node -e 'console.log(1)'",
    );
    assert_shell_scope(
        "powershell.exe -NoProfile -Command Get-Date",
        "bash:powershell.exe -noprofile -command get-date",
        "powershell.exe -NoProfile -Command Get-Date",
    );
    assert_shell_scope(
        "pwsh -File script.ps1",
        "bash:pwsh -file script.ps1",
        "pwsh -File script.ps1",
    );
    assert_shell_scope(
        r"C:\Windows\System32\cmd.exe /c dir",
        r"bash:c:\windows\system32\cmd.exe /c dir",
        r"C:\Windows\System32\cmd.exe /c dir",
    );

    for command in [
        "sudo rm -rf /tmp/x",
        "xargs rm",
        "find . -name '*.tmp' -delete",
        "docker run --rm alpine echo hi",
        "env FOO=1 ls",
        "eval \"ls\"",
        "npx --yes pkg arg",
        "luajit script.lua",
    ] {
        assert_eq!(
            shell(command),
            ApprovalScope {
                key: format!("bash:{}", command.to_lowercase()),
                label: command.to_owned(),
            },
            "command should be pinned: {command}"
        );
    }

    // 仅版本号形式的家族后缀才按执行载体处理，不误伤同名开头的普通工具。
    assert_shell_scope(
        "pythonista script.py arg2",
        "bash:pythonista script.py",
        "pythonista script.py",
    );
}

#[test]
fn dangerous_verbs_git_push_and_sed_are_pinned_to_the_full_command() {
    for command in [
        "rm -rf /tmp/build",
        "RM -RF /tmp/build",
        r"C:\tools\RM.EXE -f x",
        "chmod 777 deploy.sh",
        "chown user file",
        "chgrp staff file",
        "chattr +i file",
        "pkill node",
        "kill -9 1234",
        "killall node",
        "sed -n 1p file.txt",
        "git push",
        "git push origin main",
        "git push --force origin main",
    ] {
        assert_eq!(
            shell(command),
            ApprovalScope {
                key: format!("bash:{}", command.to_lowercase()),
                label: command.to_owned(),
            },
            "command should be pinned: {command}"
        );
    }

    assert_ne!(shell("rm -rf /tmp/a").key, shell("rm -rf /").key);
    assert_ne!(
        shell("git push origin main").key,
        shell("git push --force origin main").key
    );
    assert_shell_scope("git status", "bash:git status", "git status");
}

#[test]
fn package_script_runners_are_pinned_to_the_full_command() {
    for command in [
        "npm run build",
        "npm run dev",
        "pnpm run test",
        "yarn run lint",
        "bun run dev",
        "npm exec -- pkg",
        "pnpm dlx pkg",
        "yarn dlx pkg",
    ] {
        assert_eq!(
            shell(command),
            ApprovalScope {
                key: format!("bash:{}", command.to_lowercase()),
                label: command.to_owned(),
            },
            "command should be pinned: {command}"
        );
    }

    assert_ne!(shell("npm run build").key, shell("npm run evil").key);
    assert_shell_scope("npm test", "bash:npm test", "npm test");
    assert_shell_scope("npm install", "bash:npm install", "npm install");
    assert_shell_scope(
        "npm test -- --watch",
        "bash:npm test -- --watch",
        "npm test -- --watch",
    );
}

#[test]
fn following_flags_extend_the_prefix_scope() {
    assert_shell_scope("git reset HEAD", "bash:git reset", "git reset");
    assert_shell_scope(
        "git reset HEAD --hard",
        "bash:git reset --hard",
        "git reset --hard",
    );
    assert_ne!(
        shell("git reset HEAD").key,
        shell("git reset HEAD --hard").key
    );

    assert_shell_scope("git clean -n .", "bash:git clean -n", "git clean -n");
    assert_shell_scope("git clean -fdx", "bash:git clean -fdx", "git clean -fdx");
    assert_ne!(shell("git clean -n .").key, shell("git clean -fdx").key);

    assert_shell_scope(
        "git status --short --branch",
        "bash:git status --short --branch",
        "git status --short --branch",
    );
    assert_shell_scope(
        "git log --oneline -5 file",
        "bash:git log --oneline -5",
        "git log --oneline -5",
    );
    assert_shell_scope(
        "cargo test --all --quiet",
        "bash:cargo test --all --quiet",
        "cargo test --all --quiet",
    );
}

#[test]
fn background_tools_scope_by_task_id_and_input_json() {
    assert_eq!(
        approval_scope("background_send", &json!({ "taskId": "task-1" })),
        ApprovalScope {
            key: r#"["background_send","task-1",null]"#.to_owned(),
            label: "background_send · task-1".to_owned(),
        }
    );
    assert_eq!(
        approval_scope(
            "background_send",
            &json!({ "taskId": "task-1", "input": null })
        ),
        approval_scope("background_send", &json!({ "taskId": "task-1" }))
    );
    assert_eq!(
        approval_scope(
            "background_send",
            &json!({ "taskId": "task-1", "input": "hello\n\"x\"" })
        ),
        ApprovalScope {
            key: r#"["background_send","task-1","hello\n\"x\""]"#.to_owned(),
            label: "background_send · task-1".to_owned(),
        }
    );
    assert_eq!(
        approval_scope(
            "background_send",
            &json!({ "taskId": "任务一", "input": false })
        ),
        ApprovalScope {
            key: r#"["background_send","任务一",false]"#.to_owned(),
            label: "background_send · 任务一".to_owned(),
        }
    );
    // preserve_order 保留输入字段顺序，对齐 JS JSON.stringify。
    assert_eq!(
        approval_scope(
            "background_stop",
            &json!({ "taskId": "t2", "input": { "z": 1, "a": [true, null] } })
        ),
        ApprovalScope {
            key: r#"["background_stop","t2",{"z":1,"a":[true,null]}]"#.to_owned(),
            label: "background_stop · t2".to_owned(),
        }
    );

    // taskId 不是字符串、缺失或参数不是对象时走普通工具名作用域。
    for (tool, args) in [
        ("background_send", json!({ "taskId": 7, "input": "x" })),
        ("background_send", json!({})),
        ("background_stop", json!({ "taskId": null })),
        ("background_send", json!("task-1")),
        ("background_stop", Value::Null),
    ] {
        assert_eq!(
            approval_scope(tool, &args),
            ApprovalScope {
                key: tool.to_owned(),
                label: tool.to_owned(),
            },
            "tool: {tool}, args: {args}"
        );
    }
}

#[test]
fn unicode_truncation_counts_scalars_and_case_folding_keeps_label_case() {
    let emoji_command = format!("echo {}", "😀".repeat(60));
    let scope = shell(&emoji_command);
    assert_eq!(scope.label.chars().count(), 48);
    assert!(scope.label.ends_with('…'));
    assert_eq!(scope.label.chars().filter(|c| *c == '😀').count(), 42);
    assert_eq!(scope.key, format!("bash:echo {}", "😀".repeat(60)));

    let exactly_48 = "a".repeat(48);
    assert_shell_scope(&exactly_48, &format!("bash:{exactly_48}"), &exactly_48);

    let over_48 = "a".repeat(49);
    let expected_label = format!("{}…", "a".repeat(47));
    assert_shell_scope(&over_48, &format!("bash:{over_48}"), &expected_label);

    assert_shell_scope("ECHO ÄBC", "bash:echo äbc", "ECHO ÄBC");
}

#[test]
fn whitespace_trimming_and_full_command_lowercasing_follow_js_semantics() {
    assert_shell_scope(
        "  \u{feff}echo ok && rm -rf x  ",
        "bash:echo ok && rm -rf x",
        "echo ok && rm -rf x",
    );

    let raw = "BASH -C \"Echo Hi && RM -RF X\"";
    let scope = shell(raw);
    assert_eq!(scope.label, raw);
    assert_eq!(scope.key, format!("bash:{}", raw.to_lowercase()));

    assert_shell_scope("  ls  ", "bash:ls", "ls");
}
