//! 对应 `kit/sweep.ts`：按字素簇做中心峰值混色扫光。

use crate::term::color::{Rgb, mix_color, rgb_fg};
use crate::term::text::graphemes;

#[derive(Debug, Clone, PartialEq)]
pub struct AnimationFrame {
    pub spinner: String,
    pub sweep_phase: f64,
}

pub const SWEEP_RADIUS: f64 = 6.0;

pub fn swept(text: &str, phase: f64, base: Rgb, highlight: Rgb, radius: f64) -> String {
    let chars = graphemes(text);
    let center = -radius + phase * (chars.len() as f64 + radius * 2.0);
    let mut out = String::with_capacity(chars.len() * 20 + 4);
    for (index, ch) in chars.iter().enumerate() {
        let t = 1.0 - ((index as f64 - center).abs() / radius);
        let color = mix_color(base, highlight, t);
        out.push_str(&rgb_fg(color));
        out.push_str(ch);
    }
    out.push_str("\x1b[0m");
    out
}
