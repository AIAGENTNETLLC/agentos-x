//! WP-1 · agent 人设（简单稳定·配置式·从 AGENTX_HOME/persona/agent.json 加载）。
//!
//! # 设计约定
//!
//! - `AgentPersona` 是 agent 的稳定身份：名字 + 基本风格 + 角色 + 输出契约描述。
//! - 从 `<AGENTX_HOME>/persona/agent.json` 读取，**缺文件或读取失败一律返回中性默认**，不崩溃。
//! - 文件权限 0644 即可（非密钥）。
//! - 不自演化（本阶段 LLM 撑不起真正的自我人格演化，见设计稿 §一.1）。
//!
//! # WP-2/WP-3 接口说明
//!
//! WP-3 人设注入时只需调用 `load_agent_persona(home)` 取得 `AgentPersona`，
//! 再结合 `relationship::RelationshipStore::load_relationship` 取得用户人设，
//! 组装成 `build_system_prompt(agent_persona, user_persona_opt)`（WP-3 实现）。

use serde::{Deserialize, Serialize};
use std::path::Path;

/// Agent 自身人设（简单稳定·跨所有用户连续）。
///
/// 字段均为可选以兼容不完整配置文件，`Default` 提供中性默认值。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgentPersona {
    /// agent 名字（如 "Kira"、"助理"），用于 system prompt 自我介绍。
    #[serde(default = "default_agent_name")]
    pub name: String,

    /// 基本输出风格（如 "简洁直接，中文为主"）。
    #[serde(default = "default_agent_style")]
    pub style: String,

    /// 角色定位（如 "通用助理"、"工程 agent"）。
    #[serde(default = "default_agent_role")]
    pub role: String,

    /// 输出契约描述（如 "回复以 JSON 或自然语言为主，工具调用遵循平台标准"）。
    #[serde(default = "default_output_contract")]
    pub output_contract: String,
}

fn default_agent_name() -> String {
    "助理".to_string()
}
fn default_agent_style() -> String {
    "简洁直接，中文为主".to_string()
}
fn default_agent_role() -> String {
    "通用助理".to_string()
}
fn default_output_contract() -> String {
    "回复以自然语言或结构化 JSON 为主，工具调用遵循平台标准".to_string()
}

impl Default for AgentPersona {
    fn default() -> Self {
        Self {
            name: default_agent_name(),
            style: default_agent_style(),
            role: default_agent_role(),
            output_contract: default_output_contract(),
        }
    }
}

/// 从 `<agentx_home>/persona/agent.json` 加载 agent 人设。
///
/// - 文件不存在 → 返回 `AgentPersona::default()`（中性默认），不报错。
/// - 文件存在但解析失败 → warn 日志后同样返回默认值，不崩溃。
/// - 字段缺失由 `serde(default)` 逐字段补默认，不要求文件字段齐全。
pub fn load_agent_persona(agentx_home: &Path) -> AgentPersona {
    let path = agentx_home.join("persona").join("agent.json");

    if !path.exists() {
        tracing::debug!(
            path = %path.display(),
            "agent persona 文件不存在，使用中性默认人设"
        );
        return AgentPersona::default();
    }

    match std::fs::read_to_string(&path) {
        Ok(content) => match serde_json::from_str::<AgentPersona>(&content) {
            Ok(persona) => {
                tracing::debug!(
                    path = %path.display(),
                    name = %persona.name,
                    "agent persona 已加载"
                );
                persona
            }
            Err(e) => {
                tracing::warn!(
                    path = %path.display(),
                    error = %e,
                    "agent persona JSON 解析失败，使用中性默认人设"
                );
                AgentPersona::default()
            }
        },
        Err(e) => {
            tracing::warn!(
                path = %path.display(),
                error = %e,
                "agent persona 文件读取失败，使用中性默认人设"
            );
            AgentPersona::default()
        }
    }
}

// ─── 单元测试 ──────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use tempfile::TempDir;

    /// 文件不存在 → 返回默认人设，name 非空。
    #[test]
    fn load_no_file_returns_default() {
        let tmp = TempDir::new().unwrap();
        let persona = load_agent_persona(tmp.path());
        // 默认值不为空字符串
        assert!(!persona.name.is_empty());
        assert!(!persona.style.is_empty());
        assert!(!persona.role.is_empty());
    }

    /// 完整 JSON 文件 → 正确读出所有字段。
    #[test]
    fn load_valid_file_reads_fields() {
        let tmp = TempDir::new().unwrap();
        let persona_dir = tmp.path().join("persona");
        std::fs::create_dir_all(&persona_dir).unwrap();
        let mut f = std::fs::File::create(persona_dir.join("agent.json")).unwrap();
        let content = r#"{
                "name": "Kira",
                "style": "温暖简洁",
                "role": "工程助理",
                "output_contract": "优先 JSON 结构化输出"
            }"#;
        f.write_all(content.as_bytes()).unwrap();

        let persona = load_agent_persona(tmp.path());
        assert_eq!(persona.name, "Kira");
        assert_eq!(persona.style, "温暖简洁");
        assert_eq!(persona.role, "工程助理");
        assert_eq!(persona.output_contract, "优先 JSON 结构化输出");
    }

    /// 部分字段缺失 → 缺失字段用默认值填补，已有字段正确。
    #[test]
    fn load_partial_file_fills_defaults() {
        let tmp = TempDir::new().unwrap();
        let persona_dir = tmp.path().join("persona");
        std::fs::create_dir_all(&persona_dir).unwrap();
        let mut f = std::fs::File::create(persona_dir.join("agent.json")).unwrap();
        // 只写 name，其余缺失
        f.write_all(b"{\"name\": \"Nova\"}").unwrap();

        let persona = load_agent_persona(tmp.path());
        assert_eq!(persona.name, "Nova");
        // 其余字段用默认补全，非空
        assert!(!persona.style.is_empty());
        assert!(!persona.role.is_empty());
    }

    /// 破损 JSON → 返回默认，不 panic。
    #[test]
    fn load_invalid_json_returns_default() {
        let tmp = TempDir::new().unwrap();
        let persona_dir = tmp.path().join("persona");
        std::fs::create_dir_all(&persona_dir).unwrap();
        let mut f = std::fs::File::create(persona_dir.join("agent.json")).unwrap();
        f.write_all(b"not valid json {").unwrap();

        let persona = load_agent_persona(tmp.path()); // 不 panic
        assert!(!persona.name.is_empty()); // 返回默认
    }
}
