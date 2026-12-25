//! 按钮与 Toast 组件，对应 `kit/button.ts` 与 `kit/toast.ts`。

use crate::term::theme::{ACCENT, RESET, SURFACE, TEXT_DISABLED, TEXT_SUBTLE};

pub fn button_text(label: &str, focused: bool, disabled: bool) -> String {
    let color = if disabled {
        TEXT_DISABLED
    } else if focused {
        ACCENT
    } else {
        TEXT_SUBTLE
    };
    format!("{SURFACE}{color}{label}{RESET}")
}
