//! 打开对话流链接：只接受安全协议，再交给系统默认处理器。

const ALLOWED_PREFIXES: [&str; 4] = ["http://", "https://", "mailto:", "file://"];

/// 校验 OSC 8 / Markdown 链接目标，拒绝控制字符和不支持的协议。
pub fn validate_link_target(target: &str) -> Result<String, String> {
    let value = target.trim();
    if value.is_empty() {
        return Err("empty link".to_owned());
    }
    if value
        .chars()
        .any(|ch| (ch as u32) < 0x20 || (ch as u32) == 0x7f)
    {
        return Err("link contains control characters".to_owned());
    }
    let lower = value.to_ascii_lowercase();
    if ALLOWED_PREFIXES
        .iter()
        .any(|prefix| lower.starts_with(prefix))
    {
        Ok(value.to_owned())
    } else {
        Err("unsupported link scheme".to_owned())
    }
}

/// 用系统默认浏览器/文件处理器打开已校验的链接。
pub fn open_link(target: &str) -> Result<(), String> {
    let value = validate_link_target(target)?;
    open_validated(&value)
}

#[cfg(windows)]
fn open_validated(target: &str) -> Result<(), String> {
    use std::process::Command;

    Command::new("rundll32.exe")
        .args(["url.dll,FileProtocolHandler", target])
        .spawn()
        .map(|_| ())
        .map_err(|error| error.to_string())
}

#[cfg(target_os = "macos")]
fn open_validated(target: &str) -> Result<(), String> {
    use std::process::Command;

    Command::new("open")
        .arg(target)
        .spawn()
        .map(|_| ())
        .map_err(|error| error.to_string())
}

#[cfg(all(unix, not(target_os = "macos")))]
fn open_validated(target: &str) -> Result<(), String> {
    use std::process::Command;

    Command::new("xdg-open")
        .arg(target)
        .spawn()
        .map(|_| ())
        .map_err(|error| error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_supported_link_schemes() {
        assert_eq!(
            validate_link_target(" https://example.com/a?b=1 ").unwrap(),
            "https://example.com/a?b=1"
        );
        assert!(validate_link_target("http://example.com").is_ok());
        assert!(validate_link_target("mailto:user@example.com").is_ok());
        assert!(validate_link_target("file:///C:/work/a%20b.rs").is_ok());
        assert!(validate_link_target("FILE:///tmp/a").is_ok());
    }

    #[test]
    fn rejects_unsupported_or_control_character_targets() {
        assert!(validate_link_target("").is_err());
        assert!(validate_link_target("javascript:alert(1)").is_err());
        assert!(validate_link_target("cmd /c calc").is_err());
        assert!(validate_link_target("https://example.com/\ncalc").is_err());
        assert!(validate_link_target("https://example.com/\x1b[0m").is_err());
    }
}
