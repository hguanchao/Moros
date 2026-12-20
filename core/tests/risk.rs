use moros_core::events::Risk;
use moros_core::harness::{
    FILE_TOOL_RISK, RiskLevel, assess_command_risk, is_auto_approved, split_command_segments,
    tokenize_command_segment,
};

fn assert_level(command: &str, expected: Risk) {
    let result = assess_command_risk(command);
    assert_eq!(
        result.level, expected,
        "command {command:?} got {:?}/{}",
        result.level, result.rule
    );
}

fn assert_rule(command: &str, level: Risk, rule: &str) {
    let result = assess_command_risk(command);
    assert_eq!(
        (result.level, result.rule),
        (level, rule),
        "command {command:?}"
    );
}

#[test]
fn low_commands_match_ts_cases() {
    let commands = [
        "ls -la",
        "git status",
        "git diff --stat",
        "npm test",
        "npm run build",
        "pytest -q",
        "cargo test",
        "tsc --noEmit",
        "docker --version",
        "python scripts/build.py",
        "bash -x scripts/build.sh",
        "cd src && npm test",
        "sed -n '1,5p' package.json",
        "echo 'a;b'",
    ];
    for command in commands {
        assert_level(command, Risk::Low);
    }
}

#[test]
fn medium_commands_match_ts_cases() {
    let commands = [
        "git commit -m 'x'",
        "mkdir -p out",
        "cp a b",
        "sed -i 's/a/b/' file",
        "prettier --write src",
    ];
    for command in commands {
        assert_level(command, Risk::Medium);
    }
}

#[test]
fn high_commands_match_ts_cases() {
    let commands = [
        "curl https://example.com",
        "rm -rf build",
        "bash -c 'npm test'",
        "bash -lc 'curl https://example.com'",
        "node -e 'process.exit(0)'",
        "node -p '1+1'",
        "python -uc 'print(1)'",
        "powershell -EncodedCommand ZQBjAGgAbwA=",
        "npx cowsay hi",
        "npm install left-pad",
        "pip install requests",
        "git push origin main",
        "git reset --hard HEAD~1",
        "docker ps",
        "sudo rm -rf /",
        "frobnicate --now",
    ];
    for command in commands {
        assert_level(command, Risk::High);
    }
}

#[test]
fn windows_paths_and_script_suffixes_are_stripped_before_matching() {
    assert_rule(
        r"C:\Windows\System32\curl.exe https://example.com",
        Risk::High,
        "network-egress",
    );
    assert_rule(
        r"C:\Tools\NPM.CMD install left-pad",
        Risk::High,
        "package-install",
    );
    assert_rule(
        "scripts/remove-item.ps1 build",
        Risk::High,
        "destructive-command",
    );
    assert_rule("/bin/rm.sh -rf build", Risk::High, "destructive-command");
    assert_rule("tools/echo.bat hi", Risk::Low, "read-only");
    // 只剥末尾一个受支持的后缀；不被支持的后缀保持原样，最终按未知命令保守处理。
    assert_rule("tool.exe.bak", Risk::High, "unknown-command");
}

#[test]
fn auto_mode_only_blocks_high_and_file_tool_risk_is_medium() {
    let low: RiskLevel = Risk::Low;
    let medium: RiskLevel = Risk::Medium;
    let high: RiskLevel = Risk::High;
    assert!(is_auto_approved(low));
    assert!(is_auto_approved(medium));
    assert!(!is_auto_approved(high));

    assert_eq!(FILE_TOOL_RISK.level, Risk::Medium);
    assert_eq!(FILE_TOOL_RISK.rule, "file-write");
    assert!(is_auto_approved(FILE_TOOL_RISK.level));
}

#[test]
fn empty_whitespace_and_separator_only_commands_are_no_command() {
    for command in ["", "   ", "\t\n", ";", " && || ", "\n\r;\n"] {
        assert_rule(command, Risk::Low, "no-command");
    }
}

#[test]
fn unrecognized_commands_are_high_unknown_command() {
    assert_rule("frobnicate --now", Risk::High, "unknown-command");
    assert_rule("custom-tool", Risk::High, "unknown-command");
}

#[test]
fn representative_rule_ids_follow_the_table_order() {
    let cases = [
        ("ls -la", Risk::Low, "read-only"),
        ("git status", Risk::Low, "git-read"),
        ("git diff --stat", Risk::Low, "git-read"),
        ("git commit -m x", Risk::Medium, "git-write"),
        ("git reset", Risk::Medium, "git-other"),
        ("git reset --hard HEAD", Risk::High, "git-destructive"),
        ("git push origin main", Risk::High, "git-destructive"),
        ("mkdir -p out", Risk::Medium, "workspace-mutation"),
        ("cp a b", Risk::Medium, "workspace-mutation"),
        ("sed -n 1p file", Risk::Low, "read-only"),
        ("sed -i s/a/b/ file", Risk::Medium, "workspace-mutation"),
        ("black", Risk::Medium, "workspace-mutation"),
        ("black --check", Risk::Low, "build-test"),
        ("prettier --write src", Risk::Medium, "workspace-mutation"),
        ("eslint --fix src", Risk::Medium, "workspace-mutation"),
        ("ruff --fix", Risk::Medium, "workspace-mutation"),
        ("npm test", Risk::Low, "build-test"),
        ("npm run build", Risk::Low, "build-test"),
        ("cargo test", Risk::Low, "build-test"),
        ("python scripts/build.py", Risk::Low, "repo-script"),
        ("bash -x scripts/build.sh", Risk::Low, "repo-script"),
        ("docker --version", Risk::Low, "version-probe"),
        ("docker ps", Risk::High, "infra-control"),
        ("sudo rm -rf /", Risk::High, "privilege-escalation"),
        ("curl https://example.com", Risk::High, "network-egress"),
        ("rm -rf build", Risk::High, "destructive-command"),
        ("npx cowsay hi", Risk::High, "download-and-run"),
        ("npm install left-pad", Risk::High, "package-install"),
    ];
    for (command, level, rule) in cases {
        assert_rule(command, level, rule);
    }
}

#[test]
fn version_probe_takes_precedence_but_requires_exactly_one_flag_like_arg() {
    for command in [
        "docker --version",
        "git version",
        "python --version",
        "python -V",
        "cargo -version",
        "pip --version",
    ] {
        assert_rule(command, Risk::Low, "version-probe");
    }
    assert_rule("docker --version extra", Risk::High, "infra-control");
    assert_rule("ls --version", Risk::Low, "version-probe");
}

#[test]
fn inline_interpreter_flags_and_combined_short_flags_are_high() {
    for command in [
        "bash -c 'npm test'",
        "bash -lc 'curl https://example.com'",
        "sh -xc 'echo hi'",
        "cmd /C dir",
        "cmd /K echo hi",
        "powershell -EncodedCommand ZQBjAGgAbwA=",
        "powershell -Command Get-ChildItem",
        "pwsh -ec Get-ChildItem",
        "node -e 'process.exit(0)'",
        "node -p '1+1'",
        "node --print '1+1'",
        "deno -e 'console.log(1)'",
        "python -uc 'print(1)'",
        "python3 --eval 'print(1)'",
        "py -c 'print(1)'",
        "perl -pe 's/a/b/'",
        "ruby -e 'puts 1'",
        "php -r 'echo 1;'",
        "lua -e 'print(1)'",
        "rscript -e 'print(1)'",
    ] {
        assert_level(command, Risk::High);
    }
    // 合并短开关必须按纯字母解释；带值开关与普通脚本不误判为内联。
    assert_rule("python -W error script.py", Risk::Low, "repo-script");
    assert_rule("node -W=error script.js", Risk::Low, "repo-script");
    assert_rule("node --check script.js", Risk::Low, "repo-script");
    assert_rule("python script.py --eval", Risk::High, "interpreter-inline");
}

#[test]
fn workspace_mutation_and_formatter_rules_match_exact_flags() {
    let cases = [
        ("touch a", Risk::Medium, "workspace-mutation"),
        ("mv a b", Risk::Medium, "workspace-mutation"),
        ("tee out.txt", Risk::Medium, "workspace-mutation"),
        ("set-content a.txt x", Risk::Medium, "workspace-mutation"),
        ("sed -i 's/a/b/' file", Risk::Medium, "workspace-mutation"),
        (
            "sed --in-place 's/a/b/' file",
            Risk::Medium,
            "workspace-mutation",
        ),
        ("sed -n '1,5p' package.json", Risk::Low, "read-only"),
        ("prettier src", Risk::Low, "build-test"),
        ("prettier --write src", Risk::Medium, "workspace-mutation"),
        ("prettier --check src", Risk::Low, "build-test"),
        ("eslint src", Risk::Low, "build-test"),
        ("eslint --fix src", Risk::Medium, "workspace-mutation"),
        ("ruff check", Risk::Low, "build-test"),
        ("ruff check --fix", Risk::Medium, "workspace-mutation"),
        ("black src", Risk::Medium, "workspace-mutation"),
        ("black --check src", Risk::Low, "build-test"),
    ];
    for (command, level, rule) in cases {
        assert_rule(command, level, rule);
    }
}

#[test]
fn package_install_branches_cover_each_ecosystem() {
    for command in [
        "npm install left-pad",
        "npm i left-pad",
        "pnpm add left-pad",
        "yarn upgrade left-pad",
        "bun install",
        "pip install requests",
        "pip3 install requests",
        "uv pip install requests",
        "poetry add requests",
        "conda update requests",
        "mamba uninstall requests",
        "apt install curl",
        "apt-get update",
        "brew install curl",
        "winget install curl",
        "cargo install ripgrep",
        "go install example.com/tool@latest",
        "gem install rails",
        "gem update rails",
        "composer require foo/bar",
        "composer install",
        "composer update",
        "dotnet add package Foo",
    ] {
        assert_rule(command, Risk::High, "package-install");
    }
    for (command, rule) in [
        ("npm test", "build-test"),
        ("npm run dev", "build-test"),
        ("pnpm test", "build-test"),
        ("yarn start", "build-test"),
        ("bun test", "build-test"),
        ("bun run build", "build-test"),
        ("cargo build", "build-test"),
        ("go test ./...", "build-test"),
        ("dotnet build", "build-test"),
        ("deno test", "build-test"),
    ] {
        assert_rule(command, Risk::Low, rule);
    }
}

#[test]
fn git_rules_split_destructive_write_read_and_other() {
    for command in [
        "git clean -fd",
        "git rebase main",
        "git rebase -i HEAD~2",
        "git filter-branch main",
        "git filter-repo --force",
        "git push origin main",
        "git rm file",
        "git reset --hard HEAD~1",
    ] {
        assert_rule(command, Risk::High, "git-destructive");
    }
    for command in [
        "git add .",
        "git commit -m x",
        "git merge main",
        "git tag v1",
        "git switch main",
        "git checkout main",
        "git stash",
        "git restore file",
        "git fetch",
        "git pull",
        "git config user.name x",
        "git init",
        "git worktree list",
        "git cherry-pick abc",
        "git mv a b",
        "git am patch",
        "git apply patch",
        "git notes add",
    ] {
        assert_rule(command, Risk::Medium, "git-write");
    }
    for command in [
        "git status",
        "git diff",
        "git log",
        "git show",
        "git branch",
        "git remote -v",
        "git blame file",
        "git rev-parse HEAD",
        "git describe",
        "git ls-files",
        "git shortlog",
        "git grep x",
        "git help",
        "git whatchanged",
        "git reflog",
    ] {
        assert_rule(command, Risk::Low, "git-read");
    }
    for command in ["git reset", "git unknown-subcommand", "git"] {
        assert_rule(command, Risk::Medium, "git-other");
    }
}

#[test]
fn chains_take_highest_severity_and_keep_earliest_rule_on_ties() {
    assert_rule(
        "cd src && npm test && rm -rf dist",
        Risk::High,
        "destructive-command",
    );
    assert_rule("cd src && npm test", Risk::Low, "navigation");
    assert_rule("cd src || exit 1", Risk::Low, "navigation");
    assert_rule(
        "echo a; curl https://example.com",
        Risk::High,
        "network-egress",
    );
    assert_rule("cd x\nrm -rf y", Risk::High, "destructive-command");
    assert_rule("git status && frobnicate", Risk::High, "unknown-command");
    assert_rule("echo hi; frobnicate", Risk::High, "unknown-command");
    assert_rule("frobnicate; echo hi", Risk::High, "unknown-command");
    assert_rule("git commit -m x && mkdir out", Risk::Medium, "git-write");
    assert_rule(
        "mkdir out && git commit -m x",
        Risk::Medium,
        "workspace-mutation",
    );
}

#[test]
fn quoted_separators_do_not_split_or_severity_escalate() {
    assert_rule("echo 'a;b'", Risk::Low, "read-only");
    assert_rule("echo \"a&&b\"", Risk::Low, "read-only");
    assert_rule("echo 'a;rm -rf /'", Risk::Low, "read-only");
    assert_rule("echo \"curl https://example.com\"", Risk::Low, "read-only");
    assert_level("php -r 'echo 1; echo 2;'", Risk::High);
}

#[test]
fn command_text_helpers_are_public_and_quote_aware() {
    assert_eq!(
        split_command_segments("a;'b;c';d&&e|f\ng"),
        vec!["a", "'b;c'", "d", "", "e", "f", "g"]
    );
    assert_eq!(
        tokenize_command_segment("sed -n '1,5p' package.json"),
        vec!["sed", "-n", "1,5p", "package.json"]
    );
    assert_eq!(
        tokenize_command_segment("echo \"a b\" ''"),
        vec!["echo", "a b"]
    );
}
