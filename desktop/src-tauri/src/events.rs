//! 宿主推送到渲染层的消息（对应 TS `PushMessage`）。

use std::sync::Arc;

use moros_core::session::SessionMeta;
use serde::Serialize;

pub const PUSH_EVENT: &str = "moros:push";

pub type PushSink = Arc<dyn Fn(PushMessage) + Send + Sync>;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "type", rename_all = "kebab-case")]
pub enum PushMessage {
    Workspace { paths: Vec<String> },
    SessionsChanged,
    SessionUpdated { meta: SessionMeta },
    SessionPins { ids: Vec<String> },
    SidebarWidth { width: u32 },
    PanelWidth { width: u32 },
}

#[cfg(test)]
mod tests {
    use super::*;
    use moros_core::events::Mode;

    #[test]
    fn workspace_message_matches_desktop_contract() {
        let message = PushMessage::Workspace {
            paths: vec!["src/main.rs".to_owned()],
        };
        let value = serde_json::to_value(&message).unwrap();
        assert_eq!(
            value,
            serde_json::json!({
                "type": "workspace",
                "paths": ["src/main.rs"],
            })
        );
    }

    #[test]
    fn sessions_changed_message_matches_desktop_contract() {
        let value = serde_json::to_value(PushMessage::SessionsChanged).unwrap();
        assert_eq!(value, serde_json::json!({ "type": "sessions-changed" }));
    }

    #[test]
    fn session_pins_message_matches_desktop_contract() {
        let value = serde_json::to_value(PushMessage::SessionPins {
            ids: vec!["s-1".to_owned(), "s-2".to_owned()],
        })
        .unwrap();
        assert_eq!(
            value,
            serde_json::json!({
                "type": "session-pins",
                "ids": ["s-1", "s-2"],
            })
        );
    }

    #[test]
    fn sidebar_width_message_matches_desktop_contract() {
        let value = serde_json::to_value(PushMessage::SidebarWidth { width: 360 }).unwrap();
        assert_eq!(
            value,
            serde_json::json!({
                "type": "sidebar-width",
                "width": 360,
            })
        );
    }

    #[test]
    fn panel_width_message_matches_desktop_contract() {
        let value = serde_json::to_value(PushMessage::PanelWidth { width: 420 }).unwrap();
        assert_eq!(
            value,
            serde_json::json!({
                "type": "panel-width",
                "width": 420,
            })
        );
    }

    #[test]
    fn session_updated_message_matches_desktop_contract() {
        let message = PushMessage::SessionUpdated {
            meta: SessionMeta {
                id: "session-1".to_owned(),
                title: "Restored".to_owned(),
                project_root: "E:\\Projects\\Moros".to_owned(),
                workspace_root: None,
                roots: None,
                created_at: "2026-12-22T00:00:00.000Z".to_owned(),
                updated_at: "2026-12-22T00:01:00.000Z".to_owned(),
                mode: Mode::Standard,
                archived: false,
                forked_from: None,
            },
        };
        let value = serde_json::to_value(&message).unwrap();
        assert_eq!(value["type"], "session-updated");
        assert_eq!(value["meta"]["id"], "session-1");
        assert_eq!(value["meta"]["title"], "Restored");
        assert_eq!(value["meta"]["projectRoot"], "E:\\Projects\\Moros");
        assert_eq!(value["meta"]["mode"], "standard");
        assert_eq!(value["meta"]["archived"], false);
        assert!(value["meta"].get("workspaceRoot").is_none());
        assert!(value["meta"].get("roots").is_none());
        assert!(value["meta"].get("forkedFrom").is_none());
    }
}
