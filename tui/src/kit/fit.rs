//! 对应 `kit/fit.ts`（保留不超宽行的原始 ANSI，溢出时才剥色截断）。

use crate::term::text::{display_width, strip_ansi, truncate_to_width};

pub fn clip(line: &str, width: usize) -> String {
    if width == 0 {
        return String::new();
    }
    let plain = strip_ansi(line);
    if display_width(&plain) <= width {
        line.to_owned()
    } else {
        truncate_to_width(&plain, width)
    }
}

pub fn fit_line(line: &str, width: usize) -> String {
    let visible = display_width(line);
    if visible > width {
        return clip(line, width);
    }
    let mut out = String::with_capacity(line.len() + width - visible);
    out.push_str(line);
    out.push_str(&" ".repeat(width - visible));
    out
}

pub fn fit(lines: &[String], width: usize, height: usize) -> Vec<String> {
    let mut rows: Vec<String> = lines.iter().map(|line| fit_line(line, width)).collect();
    let blank = " ".repeat(width);
    while rows.len() < height {
        rows.push(blank.clone());
    }
    rows.truncate(height);
    rows
}
