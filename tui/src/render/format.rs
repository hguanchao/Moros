//! 格式化工具，逐行对应 `app/contract/format.ts`。

pub fn format_bytes(bytes: f64) -> String {
    if bytes < 1024.0 {
        return format!("{} B", js_number_to_string(bytes));
    }
    let units = ["KB", "MB", "GB"];
    let mut value = bytes / 1024.0;
    let mut unit = 0usize;
    while value >= 1024.0 && unit < units.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    let text = format!("{value:.1}");
    let trimmed = text.strip_suffix(".0").unwrap_or(&text);
    format!("{trimmed} {}", units[unit])
}

pub fn format_duration(ms: f64) -> String {
    let value = if ms.is_finite() && ms > 0.0 { ms } else { 0.0 };
    let tenths = js_round(value / 100.0) as i64;
    if tenths < 600 {
        return format!("{:.1}s", tenths as f64 / 10.0);
    }
    let total_seconds = js_round(tenths as f64 / 10.0) as i64;
    let minutes = total_seconds.div_euclid(60);
    let seconds = total_seconds.rem_euclid(60);
    if minutes < 60 {
        return if seconds == 0 {
            format!("{minutes}m")
        } else {
            format!("{minutes}m{seconds}s")
        };
    }
    let hours = minutes.div_euclid(60);
    let rest_minutes = minutes.rem_euclid(60);
    if hours < 24 {
        return if rest_minutes == 0 {
            format!("{hours}h")
        } else {
            format!("{hours}h{rest_minutes}m")
        };
    }
    let days = hours.div_euclid(24);
    let rest_hours = hours.rem_euclid(24);
    if rest_hours == 0 {
        format!("{days}d")
    } else {
        format!("{days}d{rest_hours}h")
    }
}

pub fn format_compact_tokens(tokens: f64) -> String {
    let value = tokens.max(0.0);
    if value >= 1_000_000.0 {
        return format!("{}M", trim_decimal(value / 1_000_000.0));
    }
    if value >= 1_000.0 {
        let thousands = js_round((value / 1_000.0) * 10.0) / 10.0;
        if thousands >= 1_000.0 {
            return format!("{}M", trim_decimal(thousands / 1_000.0));
        }
        return format!("{}K", trim_decimal(thousands));
    }
    if value >= 100.0 {
        let tenth = (value / 100.0).floor() / 10.0;
        return format!("{}K", js_number_to_string(tenth));
    }
    format!("{}", js_round(value) as i64)
}

fn trim_decimal(value: f64) -> String {
    let rounded = js_round(value * 10.0) / 10.0;
    if (rounded - rounded.trunc()).abs() < f64::EPSILON {
        format!("{}", rounded as i64)
    } else {
        format!("{rounded:.1}")
    }
}

fn js_number_to_string(value: f64) -> String {
    if (value - value.trunc()).abs() < f64::EPSILON {
        format!("{}", value as i64)
    } else {
        let s = format!("{value}");
        s
    }
}

pub fn first_line(text: &str, limit: usize) -> String {
    let line = text.split('\n').next().unwrap_or("");
    let chars: Vec<char> = line.chars().collect();
    if chars.len() > limit {
        let head: String = chars[..limit].iter().collect();
        format!("{head}…")
    } else {
        line.to_owned()
    }
}

fn js_round(value: f64) -> f64 {
    (value + 0.5).floor()
}
