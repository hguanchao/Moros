//! 颜色工具，对应 `term/color.ts`。

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rgb {
    pub r: u8,
    pub g: u8,
    pub b: u8,
}

impl Rgb {
    pub const fn new(r: u8, g: u8, b: u8) -> Self {
        Self { r, g, b }
    }
}

/// 线性混色：t 夹在 0..=1，四舍五入到整数通道。
pub fn mix_color(base: Rgb, highlight: Rgb, t: f64) -> Rgb {
    let t = t.clamp(0.0, 1.0);
    let channel =
        |a: u8, b: u8| -> u8 { (f64::from(a) + (f64::from(b) - f64::from(a)) * t).round() as u8 };
    Rgb {
        r: channel(base.r, highlight.r),
        g: channel(base.g, highlight.g),
        b: channel(base.b, highlight.b),
    }
}

pub fn rgb_fg(color: Rgb) -> String {
    format!("\x1b[38;2;{};{};{}m", color.r, color.g, color.b)
}
