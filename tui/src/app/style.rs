//! 主题角色：对齐原 `app/render/theme.ts` 的石墨底 + 青色强调。

use ratatui::style::{Color, Modifier, Style};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Role {
    #[default]
    Primary,
    Secondary,
    Subtle,
    Disabled,
    Accent,
    Path,
    Warning,
    Error,
    Success,
    Border,
    Scrollbar,
    Surface,
    Hover,
    CodeBg,
    Selected,
    Keyword,
    String,
    Number,
    Comment,
    Function,
    Type,
}

pub const SURFACE: Color = Color::Rgb(22, 25, 29);
pub const HOVER: Color = Color::Rgb(28, 32, 37);
pub const SELECTION_BG: Color = Color::Rgb(242, 242, 242);
pub const CODE_BG: Color = Color::Rgb(17, 20, 24);
pub const PRIMARY: Color = Color::Rgb(230, 233, 237);
pub const SECONDARY: Color = Color::Rgb(167, 176, 186);
pub const SUBTLE: Color = Color::Rgb(107, 117, 128);
pub const DISABLED: Color = Color::Rgb(74, 83, 93);
pub const ACCENT: Color = Color::Rgb(78, 201, 176);
pub const ACCENT_DIM: Color = Color::Rgb(47, 125, 109);
pub const PATH: Color = Color::Rgb(97, 175, 239);
pub const WARNING: Color = Color::Rgb(224, 175, 104);
pub const ERROR: Color = Color::Rgb(224, 108, 117);
pub const SUCCESS: Color = Color::Rgb(152, 195, 121);
pub const BORDER: Color = Color::Rgb(42, 49, 56);
pub const SCROLLBAR: Color = Color::Rgb(58, 67, 76);
pub const KEYWORD: Color = Color::Rgb(199, 146, 234);
pub const DIFF_INSERT_BG: Color = Color::Indexed(22);
pub const DIFF_DELETE_BG: Color = Color::Indexed(52);

pub fn fg(role: Role) -> Color {
    match role {
        Role::Primary | Role::Surface | Role::Hover | Role::CodeBg | Role::Selected => PRIMARY,
        Role::Secondary => SECONDARY,
        Role::Subtle => SUBTLE,
        Role::Disabled => DISABLED,
        Role::Accent => ACCENT,
        Role::Path => PATH,
        Role::Warning => WARNING,
        Role::Error => ERROR,
        Role::Success => SUCCESS,
        Role::Border => BORDER,
        Role::Scrollbar => SCROLLBAR,
        Role::Keyword => KEYWORD,
        Role::String => SUCCESS,
        Role::Number => WARNING,
        Role::Comment => SUBTLE,
        Role::Function => PATH,
        Role::Type => ACCENT,
    }
}

pub fn style(role: Role) -> Style {
    match role {
        Role::Surface => Style::default().bg(SURFACE),
        Role::Hover => Style::default().bg(HOVER),
        Role::CodeBg => Style::default().bg(CODE_BG),
        Role::Selected => Style::default()
            .bg(SELECTION_BG)
            .fg(SURFACE)
            .add_modifier(Modifier::BOLD),
        Role::Comment => Style::default().fg(SUBTLE).add_modifier(Modifier::ITALIC),
        _ => Style::default().fg(fg(role)),
    }
}

pub fn bold(role: Role) -> Style {
    style(role).add_modifier(Modifier::BOLD)
}
