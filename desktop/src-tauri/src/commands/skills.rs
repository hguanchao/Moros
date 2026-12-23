//! Tauri 命令：只读技能列表。

use moros_core::skills::SkillSummary;
use tauri::State;

use crate::error::RpcError;
use crate::state::AppState;

#[tauri::command]
pub async fn skills_list(state: State<'_, AppState>) -> Result<Vec<SkillSummary>, RpcError> {
    state.host()?.list_skills().await
}
