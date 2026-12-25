//! 强类型 TUI 组件与布局引擎（对照原版 `src/tui/kit`）。

pub mod band;
pub mod button;
pub mod card;
pub mod element;
pub mod fit;
pub mod input;
pub mod layout;
pub mod list;
pub mod menu;
pub mod page;
pub mod paint;
pub mod scroll;
pub mod statusbar;
pub mod sweep;
pub mod toast;
pub mod virtual_list;

pub use element::{Direction, Intrinsic, Node, Padding, Props, TextAlign, render_to_lines};
pub use scroll::{scroll_top_for_row, scrollbar_column, scrollbar_thumb};
pub use sweep::{AnimationFrame, swept};
