//! 模式策略表与只读叠加层（原 `packages/core/src/harness/policy.ts`）。
//!
//! 标准模式与创造模式共用执行管线，仅以静态策略数据表达差异；`plan`/`spec` 是叠加在其上的
//! 只读闸门，不修改会话已持久化的模式。审批档位（ask/auto/yolo）与 denylist 不进入策略表：
//! 前者决定“要不要问”（管线按命令风险逐次判定），后者在任何档位下都硬拦截。

use std::fmt;

use serde::{Deserialize, Serialize};

use crate::events::Mode;

/// 策略标识：两种会话模式，或只读叠加层（计划模式 / spec 工作流）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PolicyId {
    Standard,
    Creator,
    Plan,
    Spec,
}

impl PolicyId {
    /// 对齐 TS `policy.id` 的字符串形态。
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Standard => "standard",
            Self::Creator => "creator",
            Self::Plan => "plan",
            Self::Spec => "spec",
        }
    }
}

impl fmt::Display for PolicyId {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.as_str())
    }
}

/// 某一资源类别在策略下的访问结论。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AccessDecision {
    Allow,
    Approve,
    Deny,
}

/// 三类工具资源的访问表。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ResourceAccess {
    pub read: AccessDecision,
    pub write: AccessDecision,
    pub shell: AccessDecision,
}

/// 连续失败工具调用上限。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolRateLimit {
    pub max_consecutive_failures: u64,
}

/// 本次工具调用生效的策略档案。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PolicyProfile {
    pub id: PolicyId,
    /// TS 类型为字面量 `true`；当前所有档案都固定为真。
    pub sandbox_path_lock: bool,
    pub access: ResourceAccess,
    pub snapshot: bool,
    pub breakpoint: bool,
    pub tool_rate_limit: ToolRateLimit,
}

/// 只读叠加层：`None` 无叠加；`Plan` 计划模式；`Spec` spec 工作流（拒绝文案标注来源）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PolicyOverlay {
    #[default]
    None,
    Plan,
    Spec,
}

impl From<bool> for PolicyOverlay {
    fn from(plan: bool) -> Self {
        if plan { Self::Plan } else { Self::None }
    }
}

const MAX_CONSECUTIVE_FAILURES: u64 = 5;

const READ_ALLOW_WRITE_DENY_SHELL_DENY: ResourceAccess = ResourceAccess {
    read: AccessDecision::Allow,
    write: AccessDecision::Deny,
    shell: AccessDecision::Deny,
};

const STANDARD_POLICY: PolicyProfile = PolicyProfile {
    id: PolicyId::Standard,
    sandbox_path_lock: true,
    access: READ_ALLOW_WRITE_DENY_SHELL_DENY,
    snapshot: false,
    breakpoint: false,
    tool_rate_limit: ToolRateLimit {
        max_consecutive_failures: MAX_CONSECUTIVE_FAILURES,
    },
};

const CREATOR_POLICY: PolicyProfile = PolicyProfile {
    id: PolicyId::Creator,
    sandbox_path_lock: true,
    access: ResourceAccess {
        read: AccessDecision::Allow,
        write: AccessDecision::Allow,
        shell: AccessDecision::Approve,
    },
    snapshot: true,
    breakpoint: true,
    tool_rate_limit: ToolRateLimit {
        max_consecutive_failures: MAX_CONSECUTIVE_FAILURES,
    },
};

const PLAN_POLICY: PolicyProfile = PolicyProfile {
    id: PolicyId::Plan,
    sandbox_path_lock: true,
    access: READ_ALLOW_WRITE_DENY_SHELL_DENY,
    snapshot: false,
    breakpoint: false,
    tool_rate_limit: ToolRateLimit {
        max_consecutive_failures: MAX_CONSECUTIVE_FAILURES,
    },
};

const SPEC_POLICY: PolicyProfile = PolicyProfile {
    id: PolicyId::Spec,
    sandbox_path_lock: true,
    access: READ_ALLOW_WRITE_DENY_SHELL_DENY,
    snapshot: false,
    breakpoint: false,
    tool_rate_limit: ToolRateLimit {
        max_consecutive_failures: MAX_CONSECUTIVE_FAILURES,
    },
};

/// 根据会话模式与只读叠加层计算有效策略。
///
/// `overlay` 接受 `PolicyOverlay` 或 `bool`（`true` 等价于 `plan`，对齐 TS `boolean | "plan" | "spec"`）。
/// 只读叠加层优先于会话模式且不修改会话模式本身。
pub fn create_policy(mode: Mode, overlay: impl Into<PolicyOverlay>) -> PolicyProfile {
    match overlay.into() {
        PolicyOverlay::Spec => SPEC_POLICY,
        PolicyOverlay::Plan => PLAN_POLICY,
        PolicyOverlay::None => match mode {
            Mode::Standard => STANDARD_POLICY,
            Mode::Creator => CREATOR_POLICY,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn policy_ids_match_ts_wire_strings() {
        assert_eq!(PolicyId::Standard.as_str(), "standard");
        assert_eq!(PolicyId::Creator.as_str(), "creator");
        assert_eq!(PolicyId::Plan.as_str(), "plan");
        assert_eq!(PolicyId::Spec.as_str(), "spec");
        assert_eq!(PolicyId::Spec.to_string(), "spec");
    }

    #[test]
    fn overlay_converts_from_boolean_and_defaults_to_none() {
        assert_eq!(PolicyOverlay::default(), PolicyOverlay::None);
        assert_eq!(PolicyOverlay::from(false), PolicyOverlay::None);
        assert_eq!(PolicyOverlay::from(true), PolicyOverlay::Plan);
    }
}
