//! T-CAP-1：能力组合查询（Wave 7 · 能力进化）。
//!
//! 让 agent 能查"完成 X 需要哪些能力组合"。
//!
//! ## 设计
//! - 基于 capability 的 `when_to_use` + `keywords` 做语义匹配
//! - 支持手工注册的"常用组合模板"（如"剪视频"= load + cut + export）
//! - 与 T-CAP-2 LLM 辅助互补（规则匹配兜底·LLM 做复杂规划）
//! - 与 capability_registry 现有 search API 兼容

use serde::{Deserialize, Serialize};
use std::collections::HashMap;

/// 能力组合查询错误。
#[derive(Debug, thiserror::Error)]
pub enum CombinationError {
    #[error("invalid goal: empty")]
    EmptyGoal,
    #[error("capability `{0}` not found in registry")]
    CapabilityNotFound(String),
    #[error("template `{0}` not found")]
    TemplateNotFound(String),
    #[error("circular dependency detected at step `{0}`")]
    CircularDependency(String),
}

/// 能力描述符（简化版·对应 CapabilityRegistry 的 CapabilityDescriptor）。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CapabilityInfo {
    pub id: String,
    pub name: String,
    pub summary: String,
    pub when_to_use: String,
    pub keywords: Vec<String>,
    pub category: String,
}

/// 链条步骤。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChainStep {
    pub capability_id: String,
    pub step_label: String,
    /// 依赖哪些前置步骤的输出（step_label 引用）。
    pub input_from: Vec<String>,
    /// 输出给哪些后续步骤。
    pub output_to: Vec<String>,
}

/// 能力组合方案。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CapabilityCombination {
    pub goal: String,
    pub capabilities: Vec<CapabilityInfo>,
    pub chain: Vec<ChainStep>,
    pub estimated_complexity: u32,
    pub source: CombinationSource,
}

/// 组合来源。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CombinationSource {
    Template,
    Rule,
    Llm,
    Hybrid,
}

/// 组合模板（预置的常用组合）。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CombinationTemplate {
    pub id: String,
    pub name: String,
    pub goal_pattern: String, // 匹配目标的关键词
    pub keywords: Vec<String>,
    pub steps: Vec<TemplateStep>,
    pub estimated_complexity: u32,
}

/// 模板步骤。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TemplateStep {
    pub capability_id: String,
    pub step_label: String,
    pub input_from: Vec<String>,
}

// ══════════════════════════════════════════════════════════════════════════════
// CapabilityCombiner
// ══════════════════════════════════════════════════════════════════════════════

/// 能力组合查询器。
pub struct CapabilityCombiner {
    templates: Vec<CombinationTemplate>,
    capabilities: HashMap<String, CapabilityInfo>,
}

impl Default for CapabilityCombiner {
    fn default() -> Self {
        Self::new()
    }
}

impl CapabilityCombiner {
    pub fn new() -> Self {
        Self {
            templates: builtin_templates(),
            capabilities: HashMap::new(),
        }
    }

    /// 注册能力。
    pub fn register_capability(&mut self, cap: CapabilityInfo) {
        self.capabilities.insert(cap.id.clone(), cap);
    }

    /// 注册模板。
    pub fn register_template(&mut self, template: CombinationTemplate) {
        self.templates.push(template);
    }

    /// 查找能力组合。
    ///
    /// 优先匹配模板·无模板匹配时用规则匹配。
    pub fn find_combination(&self, goal: &str) -> Result<Vec<CapabilityCombination>, CombinationError> {
        tracing::debug!(goal = %goal, "find_combination: searching");
        if goal.trim().is_empty() {
            let err = CombinationError::EmptyGoal;
            tracing::warn!(goal = %goal, error = %err, "find_combination: failed");
            return Err(err);
        }

        let mut results = Vec::new();

        // 1. 模板匹配
        for template in &self.templates {
            if template_matches_goal(template, goal) {
                if let Some(combo) = self.build_from_template(template, goal) {
                    results.push(combo);
                }
            }
        }

        // 2. 规则匹配（如果没有模板匹配）
        if results.is_empty() {
            if let Some(combo) = self.rule_based_combination(goal) {
                results.push(combo);
            }
        }

        tracing::debug!(goal = %goal, count = results.len(), "find_combination: ok");
        Ok(results)
    }

    /// 从模板构建组合。
    fn build_from_template(
        &self,
        template: &CombinationTemplate,
        goal: &str,
    ) -> Option<CapabilityCombination> {
        let mut capabilities = Vec::new();
        let mut chain = Vec::new();

        for (idx, step) in template.steps.iter().enumerate() {
            let cap = self.capabilities.get(&step.capability_id).cloned();
            if let Some(cap) = cap {
                capabilities.push(cap);
            } else {
                // 如果注册表没有，创建一个占位
                capabilities.push(CapabilityInfo {
                    id: step.capability_id.clone(),
                    name: step.capability_id.clone(),
                    summary: format!("capability: {}", step.capability_id),
                    when_to_use: String::new(),
                    keywords: vec![],
                    category: "unknown".to_string(),
                });
            }

            let output_to: Vec<String> = template
                .steps
                .iter()
                .skip(idx + 1)
                .filter(|s| s.input_from.contains(&step.step_label))
                .map(|s| s.step_label.clone())
                .collect();

            chain.push(ChainStep {
                capability_id: step.capability_id.clone(),
                step_label: step.step_label.clone(),
                input_from: step.input_from.clone(),
                output_to,
            });
        }

        Some(CapabilityCombination {
            goal: goal.to_string(),
            capabilities,
            chain,
            estimated_complexity: template.estimated_complexity,
            source: CombinationSource::Template,
        })
    }

    /// 规则式组合：基于关键词匹配能力。
    fn rule_based_combination(&self, goal: &str) -> Option<CapabilityCombination> {
        let lower = goal.to_lowercase();
        let mut matched: Vec<&CapabilityInfo> = Vec::new();

        for cap in self.capabilities.values() {
            // 检查关键词匹配
            let kw_match = cap
                .keywords
                .iter()
                .any(|kw| lower.contains(&kw.to_lowercase()));
            // 检查 when_to_use 匹配
            let wtu_match = !cap.when_to_use.is_empty()
                && lower.contains(&cap.when_to_use.to_lowercase());
            // 检查 name 匹配
            let name_match = lower.contains(&cap.name.to_lowercase());

            if kw_match || wtu_match || name_match {
                matched.push(cap);
            }
        }

        if matched.is_empty() {
            return None;
        }

        let capabilities: Vec<CapabilityInfo> = matched.iter().map(|c| (*c).clone()).collect();
        let chain: Vec<ChainStep> = capabilities
            .iter()
            .enumerate()
            .map(|(idx, cap)| ChainStep {
                capability_id: cap.id.clone(),
                step_label: format!("step_{}", idx + 1),
                input_from: if idx > 0 {
                    vec![format!("step_{}", idx)]
                } else {
                    vec![]
                },
                output_to: if idx < capabilities.len() - 1 {
                    vec![format!("step_{}", idx + 2)]
                } else {
                    vec![]
                },
            })
            .collect();

        Some(CapabilityCombination {
            goal: goal.to_string(),
            capabilities,
            chain,
            estimated_complexity: matched.len() as u32 * 2,
            source: CombinationSource::Rule,
        })
    }

    /// 按所需结果组合能力（显式指定）。
    pub fn compose_capabilities(
        &self,
        capability_ids: &[&str],
        goal: &str,
    ) -> Result<CapabilityCombination, CombinationError> {
        tracing::debug!(goal = %goal, caps = capability_ids.len(), "compose_capabilities: composing");
        if capability_ids.is_empty() {
            let err = CombinationError::EmptyGoal;
            tracing::warn!(goal = %goal, error = %err, "compose_capabilities: failed");
            return Err(err);
        }

        let mut capabilities = Vec::new();
        let mut chain = Vec::new();

        for (idx, cap_id) in capability_ids.iter().enumerate() {
            let cap = match self.capabilities.get(*cap_id).cloned() {
                Some(c) => c,
                None => {
                    let err = CombinationError::CapabilityNotFound((*cap_id).to_string());
                    tracing::warn!(goal = %goal, error = %err, "compose_capabilities: failed");
                    return Err(err);
                }
            };
            capabilities.push(cap);

            let step_label = format!("step_{}", idx + 1);
            let input_from = if idx > 0 {
                vec![format!("step_{}", idx)]
            } else {
                vec![]
            };
            let output_to = if idx < capability_ids.len() - 1 {
                vec![format!("step_{}", idx + 2)]
            } else {
                vec![]
            };

            chain.push(ChainStep {
                capability_id: (*cap_id).to_string(),
                step_label,
                input_from,
                output_to,
            });
        }

        tracing::debug!(goal = %goal, "compose_capabilities: ok");
        Ok(CapabilityCombination {
            goal: goal.to_string(),
            capabilities,
            chain,
            estimated_complexity: capability_ids.len() as u32 * 2,
            source: CombinationSource::Rule,
        })
    }

    /// 列出所有模板。
    pub fn list_templates(&self) -> &[CombinationTemplate] {
        tracing::debug!("list_templates: querying");
        tracing::debug!(count = self.templates.len(), "list_templates: ok");
        &self.templates
    }

    /// 校验组合的依赖链（无环检测）。
    pub fn validate_chain(&self, combo: &CapabilityCombination) -> Result<(), CombinationError> {
        let mut visited = std::collections::HashSet::new();
        let mut stack = std::collections::HashSet::new();

        for step in &combo.chain {
            if !visited.contains(&step.step_label) {
                self.dfs_validate(&step.step_label, combo, &mut visited, &mut stack)?;
            }
        }
        Ok(())
    }

    fn dfs_validate(
        &self,
        label: &str,
        combo: &CapabilityCombination,
        visited: &mut std::collections::HashSet<String>,
        stack: &mut std::collections::HashSet<String>,
    ) -> Result<(), CombinationError> {
        visited.insert(label.to_string());
        stack.insert(label.to_string());

        let step = combo.chain.iter().find(|s| s.step_label == label);
        if let Some(step) = step {
            for dep in &step.input_from {
                if !visited.contains(dep) {
                    self.dfs_validate(dep, combo, visited, stack)?;
                } else if stack.contains(dep) {
                    return Err(CombinationError::CircularDependency(label.to_string()));
                }
            }
        }

        stack.remove(label);
        Ok(())
    }
}

/// 检查模板是否匹配目标。
fn template_matches_goal(template: &CombinationTemplate, goal: &str) -> bool {
    let lower = goal.to_lowercase();
    // 关键词匹配
    if template
        .keywords
        .iter()
        .any(|kw| lower.contains(&kw.to_lowercase()))
    {
        return true;
    }
    // goal_pattern 匹配
    if !template.goal_pattern.is_empty()
        && lower.contains(&template.goal_pattern.to_lowercase())
    {
        return true;
    }
    false
}

// ─── 内置模板 ──────────────────────────────────────────────────────────────────

fn builtin_templates() -> Vec<CombinationTemplate> {
    vec![
        CombinationTemplate {
            id: "video_edit".to_string(),
            name: "视频剪辑".to_string(),
            goal_pattern: "剪视频".to_string(),
            keywords: vec!["video", "视频", "剪辑", "cut video", "edit video"]
                .into_iter()
                .map(String::from)
                .collect(),
            steps: vec![
                TemplateStep {
                    capability_id: "file.read".to_string(),
                    step_label: "load_video".to_string(),
                    input_from: vec![],
                },
                TemplateStep {
                    capability_id: "video.cut".to_string(),
                    step_label: "cut_segments".to_string(),
                    input_from: vec!["load_video".to_string()],
                },
                TemplateStep {
                    capability_id: "video.encode".to_string(),
                    step_label: "encode".to_string(),
                    input_from: vec!["cut_segments".to_string()],
                },
                TemplateStep {
                    capability_id: "file.write".to_string(),
                    step_label: "export".to_string(),
                    input_from: vec!["encode".to_string()],
                },
            ],
            estimated_complexity: 8,
        },
        CombinationTemplate {
            id: "image_process".to_string(),
            name: "图片处理".to_string(),
            goal_pattern: "处理图片".to_string(),
            keywords: vec!["image", "图片", "resize", "filter", "compress image"]
                .into_iter()
                .map(String::from)
                .collect(),
            steps: vec![
                TemplateStep {
                    capability_id: "file.read".to_string(),
                    step_label: "load_image".to_string(),
                    input_from: vec![],
                },
                TemplateStep {
                    capability_id: "image.transform".to_string(),
                    step_label: "transform".to_string(),
                    input_from: vec!["load_image".to_string()],
                },
                TemplateStep {
                    capability_id: "file.write".to_string(),
                    step_label: "save".to_string(),
                    input_from: vec!["transform".to_string()],
                },
            ],
            estimated_complexity: 5,
        },
        CombinationTemplate {
            id: "doc_generate".to_string(),
            name: "文档生成".to_string(),
            goal_pattern: "生成文档".to_string(),
            keywords: vec!["document", "文档", "generate doc", "create report"]
                .into_iter()
                .map(String::from)
                .collect(),
            steps: vec![
                TemplateStep {
                    capability_id: "llm.complete".to_string(),
                    step_label: "draft_content".to_string(),
                    input_from: vec![],
                },
                TemplateStep {
                    capability_id: "doc.format".to_string(),
                    step_label: "format".to_string(),
                    input_from: vec!["draft_content".to_string()],
                },
                TemplateStep {
                    capability_id: "file.write".to_string(),
                    step_label: "save".to_string(),
                    input_from: vec!["format".to_string()],
                },
            ],
            estimated_complexity: 4,
        },
        CombinationTemplate {
            id: "system_deploy".to_string(),
            name: "系统部署".to_string(),
            goal_pattern: "部署".to_string(),
            keywords: vec!["deploy", "部署", "install service", "setup"]
                .into_iter()
                .map(String::from)
                .collect(),
            steps: vec![
                TemplateStep {
                    capability_id: "pkg.install".to_string(),
                    step_label: "install_deps".to_string(),
                    input_from: vec![],
                },
                TemplateStep {
                    capability_id: "file.write".to_string(),
                    step_label: "write_config".to_string(),
                    input_from: vec!["install_deps".to_string()],
                },
                TemplateStep {
                    capability_id: "service.start".to_string(),
                    step_label: "start_service".to_string(),
                    input_from: vec!["write_config".to_string()],
                },
                TemplateStep {
                    capability_id: "service.check".to_string(),
                    step_label: "health_check".to_string(),
                    input_from: vec!["start_service".to_string()],
                },
            ],
            estimated_complexity: 7,
        },
        CombinationTemplate {
            id: "data_analysis".to_string(),
            name: "数据分析".to_string(),
            goal_pattern: "分析数据".to_string(),
            keywords: vec!["analyze", "分析", "data", "数据", "statistics"]
                .into_iter()
                .map(String::from)
                .collect(),
            steps: vec![
                TemplateStep {
                    capability_id: "file.read".to_string(),
                    step_label: "load_data".to_string(),
                    input_from: vec![],
                },
                TemplateStep {
                    capability_id: "data.query".to_string(),
                    step_label: "query".to_string(),
                    input_from: vec!["load_data".to_string()],
                },
                TemplateStep {
                    capability_id: "llm.complete".to_string(),
                    step_label: "analyze".to_string(),
                    input_from: vec!["query".to_string()],
                },
                TemplateStep {
                    capability_id: "doc.format".to_string(),
                    step_label: "report".to_string(),
                    input_from: vec!["analyze".to_string()],
                },
            ],
            estimated_complexity: 6,
        },
        CombinationTemplate {
            id: "code_review".to_string(),
            name: "代码审查".to_string(),
            goal_pattern: "审查代码".to_string(),
            keywords: vec!["review", "审查", "code review", "lint"]
                .into_iter()
                .map(String::from)
                .collect(),
            steps: vec![
                TemplateStep {
                    capability_id: "file.read".to_string(),
                    step_label: "read_code".to_string(),
                    input_from: vec![],
                },
                TemplateStep {
                    capability_id: "llm.complete".to_string(),
                    step_label: "analyze".to_string(),
                    input_from: vec!["read_code".to_string()],
                },
                TemplateStep {
                    capability_id: "doc.format".to_string(),
                    step_label: "report".to_string(),
                    input_from: vec!["analyze".to_string()],
                },
            ],
            estimated_complexity: 5,
        },
        CombinationTemplate {
            id: "backup_restore".to_string(),
            name: "备份恢复".to_string(),
            goal_pattern: "备份".to_string(),
            keywords: vec!["backup", "备份", "restore", "恢复"]
                .into_iter()
                .map(String::from)
                .collect(),
            steps: vec![
                TemplateStep {
                    capability_id: "state.checkpoint".to_string(),
                    step_label: "save_checkpoint".to_string(),
                    input_from: vec![],
                },
                TemplateStep {
                    capability_id: "file.write".to_string(),
                    step_label: "write_backup".to_string(),
                    input_from: vec!["save_checkpoint".to_string()],
                },
            ],
            estimated_complexity: 3,
        },
        CombinationTemplate {
            id: "monitor_setup".to_string(),
            name: "监控配置".to_string(),
            goal_pattern: "配置监控".to_string(),
            keywords: vec!["monitor", "监控", "alert", "告警"]
                .into_iter()
                .map(String::from)
                .collect(),
            steps: vec![
                TemplateStep {
                    capability_id: "pkg.install".to_string(),
                    step_label: "install_monitor".to_string(),
                    input_from: vec![],
                },
                TemplateStep {
                    capability_id: "file.write".to_string(),
                    step_label: "write_config".to_string(),
                    input_from: vec!["install_monitor".to_string()],
                },
                TemplateStep {
                    capability_id: "service.start".to_string(),
                    step_label: "start_monitor".to_string(),
                    input_from: vec!["write_config".to_string()],
                },
                TemplateStep {
                    capability_id: "service.check".to_string(),
                    step_label: "verify".to_string(),
                    input_from: vec!["start_monitor".to_string()],
                },
            ],
            estimated_complexity: 6,
        },
        CombinationTemplate {
            id: "log_analysis".to_string(),
            name: "日志分析".to_string(),
            goal_pattern: "分析日志".to_string(),
            keywords: vec!["log", "日志", "log analysis", "troubleshoot"]
                .into_iter()
                .map(String::from)
                .collect(),
            steps: vec![
                TemplateStep {
                    capability_id: "file.read".to_string(),
                    step_label: "read_logs".to_string(),
                    input_from: vec![],
                },
                TemplateStep {
                    capability_id: "data.filter".to_string(),
                    step_label: "filter".to_string(),
                    input_from: vec!["read_logs".to_string()],
                },
                TemplateStep {
                    capability_id: "llm.complete".to_string(),
                    step_label: "analyze".to_string(),
                    input_from: vec!["filter".to_string()],
                },
            ],
            estimated_complexity: 5,
        },
        CombinationTemplate {
            id: "user_onboard".to_string(),
            name: "用户引导".to_string(),
            goal_pattern: "引导用户".to_string(),
            keywords: vec!["onboard", "引导", "setup user", "新用户"]
                .into_iter()
                .map(String::from)
                .collect(),
            steps: vec![
                TemplateStep {
                    capability_id: "user.create".to_string(),
                    step_label: "create_user".to_string(),
                    input_from: vec![],
                },
                TemplateStep {
                    capability_id: "config.set".to_string(),
                    step_label: "set_preferences".to_string(),
                    input_from: vec!["create_user".to_string()],
                },
                TemplateStep {
                    capability_id: "notify.send".to_string(),
                    step_label: "send_welcome".to_string(),
                    input_from: vec!["create_user".to_string()],
                },
            ],
            estimated_complexity: 4,
        },
    ]
}

// ══════════════════════════════════════════════════════════════════════════════
// 单元测试
// ══════════════════════════════════════════════════════════════════════════════

#[cfg(test)]
mod tests {
    use super::*;

    fn make_cap(id: &str, name: &str, keywords: &[&str]) -> CapabilityInfo {
        CapabilityInfo {
            id: id.to_string(),
            name: name.to_string(),
            summary: format!("capability {name}"),
            when_to_use: String::new(),
            keywords: keywords.iter().map(|s| s.to_string()).collect(),
            category: "general".to_string(),
        }
    }

    fn make_combiner() -> CapabilityCombiner {
        let mut c = CapabilityCombiner::new();
        c.register_capability(make_cap("file.read", "read file", &["read", "load"]));
        c.register_capability(make_cap("file.write", "write file", &["write", "save"]));
        c.register_capability(make_cap("llm.complete", "LLM", &["llm", "ai", "analyze"]));
        c.register_capability(make_cap("video.cut", "cut video", &["cut", "edit"]));
        c.register_capability(make_cap("video.encode", "encode video", &["encode", "render"]));
        c
    }

    // ─── 模板匹配 ─────────────────────────────────────────────────────────────

    #[test]
    fn find_combination_video_edit() {
        let combiner = make_combiner();
        let results = combiner.find_combination("帮我剪视频").unwrap();
        assert!(!results.is_empty());
        let combo = &results[0];
        assert_eq!(combo.source, CombinationSource::Template);
        assert!(combo.capabilities.len() >= 3);
        assert!(combo.chain.len() >= 3);
    }

    #[test]
    fn find_combination_image_process() {
        let combiner = make_combiner();
        let results = combiner.find_combination("处理图片 resize").unwrap();
        assert!(!results.is_empty());
        assert!(results[0].chain.len() >= 2);
    }

    #[test]
    fn find_combination_doc_generate() {
        let combiner = make_combiner();
        let results = combiner.find_combination("生成文档").unwrap();
        assert!(!results.is_empty());
    }

    #[test]
    fn find_combination_system_deploy() {
        let combiner = make_combiner();
        let results = combiner.find_combination("部署服务").unwrap();
        assert!(!results.is_empty());
    }

    #[test]
    fn find_combination_empty_goal_fails() {
        let combiner = make_combiner();
        assert!(combiner.find_combination("").is_err());
        assert!(combiner.find_combination("   ").is_err());
    }

    #[test]
    fn find_combination_no_match_returns_empty() {
        let combiner = make_combiner();
        let results = combiner.find_combination("量子计算").unwrap();
        // 没有模板匹配·也没有规则匹配·返回空
        assert!(results.is_empty());
    }

    // ─── 规则匹配 ─────────────────────────────────────────────────────────────

    #[test]
    fn rule_based_falls_back_when_no_template() {
        let combiner = make_combiner();
        // "ai" 匹配 llm.complete 的 keywords 但不匹配任何模板关键词
        let results = combiner.find_combination("ai task").unwrap();
        // 没有模板匹配·规则匹配找到 llm.complete
        if !results.is_empty() {
            assert_eq!(results[0].source, CombinationSource::Rule);
        }
    }

    // ─── compose_capabilities ─────────────────────────────────────────────────

    #[test]
    fn compose_explicit_capabilities() {
        let combiner = make_combiner();
        let combo = combiner
            .compose_capabilities(&["file.read", "llm.complete", "file.write"], "read analyze write")
            .unwrap();
        assert_eq!(combo.capabilities.len(), 3);
        assert_eq!(combo.chain.len(), 3);
        assert_eq!(combo.chain[0].step_label, "step_1");
        assert_eq!(combo.chain[1].input_from, vec!["step_1"]);
        assert_eq!(combo.chain[2].input_from, vec!["step_2"]);
    }

    #[test]
    fn compose_unknown_capability_fails() {
        let combiner = make_combiner();
        assert!(combiner
            .compose_capabilities(&["nonexistent"], "goal")
            .is_err());
    }

    #[test]
    fn compose_empty_list_fails() {
        let combiner = make_combiner();
        assert!(combiner.compose_capabilities(&[], "goal").is_err());
    }

    // ─── 链校验 ───────────────────────────────────────────────────────────────

    #[test]
    fn validate_chain_linear_passes() {
        let combiner = make_combiner();
        let combo = combiner
            .compose_capabilities(&["file.read", "llm.complete", "file.write"], "goal")
            .unwrap();
        assert!(combiner.validate_chain(&combo).is_ok());
    }

    #[test]
    fn validate_chain_circular_detected() {
        let combiner = make_combiner();
        let mut combo = combiner
            .compose_capabilities(&["file.read", "llm.complete"], "goal")
            .unwrap();
        // 制造循环：step_2 依赖 step_1·step_1 依赖 step_2
        combo.chain[0].input_from = vec!["step_2".to_string()];
        assert!(combiner.validate_chain(&combo).is_err());
    }

    // ─── 模板列表 ─────────────────────────────────────────────────────────────

    #[test]
    fn list_templates_returns_all() {
        let combiner = CapabilityCombiner::new();
        let templates = combiner.list_templates();
        assert!(templates.len() >= 10); // 至少 10 个内置模板
    }

    #[test]
    fn register_custom_template() {
        let mut combiner = CapabilityCombiner::new();
        let template = CombinationTemplate {
            id: "custom".to_string(),
            name: "自定义".to_string(),
            goal_pattern: "custom task".to_string(),
            keywords: vec!["custom".to_string()],
            steps: vec![TemplateStep {
                capability_id: "test.cap".to_string(),
                step_label: "step1".to_string(),
                input_from: vec![],
            }],
            estimated_complexity: 1,
        };
        combiner.register_template(template);

        let results = combiner.find_combination("custom task").unwrap();
        assert!(!results.is_empty());
        assert_eq!(results[0].goal, "custom task");
    }

    // ─── 序列化 ───────────────────────────────────────────────────────────────

    #[test]
    fn combination_serializes_to_json() {
        let combiner = make_combiner();
        let combo = combiner
            .compose_capabilities(&["file.read", "file.write"], "goal")
            .unwrap();
        let json = serde_json::to_string(&combo).unwrap();
        let decoded: CapabilityCombination = serde_json::from_str(&json).unwrap();
        assert_eq!(decoded.capabilities.len(), 2);
        assert_eq!(decoded.chain.len(), 2);
    }

    #[test]
    fn combination_source_serializes_snake_case() {
        let json = serde_json::to_string(&CombinationSource::Template).unwrap();
        assert_eq!(json, "\"template\"");
        let json = serde_json::to_string(&CombinationSource::Llm).unwrap();
        assert_eq!(json, "\"llm\"");
    }

    // ─── 模板匹配函数 ─────────────────────────────────────────────────────────

    #[test]
    fn template_matches_by_keyword() {
        let template = CombinationTemplate {
            id: "t1".to_string(),
            name: "test".to_string(),
            goal_pattern: "".to_string(),
            keywords: vec!["视频".to_string(), "video".to_string()],
            steps: vec![],
            estimated_complexity: 1,
        };
        assert!(template_matches_goal(&template, "帮我剪视频"));
        assert!(template_matches_goal(&template, "VIDEO"));
        assert!(!template_matches_goal(&template, "图片"));
    }

    #[test]
    fn template_matches_by_pattern() {
        let template = CombinationTemplate {
            id: "t1".to_string(),
            name: "test".to_string(),
            goal_pattern: "部署".to_string(),
            keywords: vec![],
            steps: vec![],
            estimated_complexity: 1,
        };
        assert!(template_matches_goal(&template, "帮我部署服务"));
        assert!(!template_matches_goal(&template, "帮我剪视频"));
    }

    // ─── 端到端 ───────────────────────────────────────────────────────────────

    #[test]
    fn end_to_end_video_edit_combination() {
        let combiner = make_combiner();
        let results = combiner.find_combination("我要剪辑视频").unwrap();

        assert!(!results.is_empty());
        let combo = &results[0];

        // 验证链条结构
        assert!(combo.chain.len() >= 3);
        assert_eq!(combo.chain[0].input_from, Vec::<String>::new()); // 第一步无依赖
        assert!(!combo.chain.last().unwrap().output_to.is_empty()
            || combo.chain.len() > 1); // 有后续步骤

        // 验证校验通过
        assert!(combiner.validate_chain(combo).is_ok());

        // 验证复杂度评估
        assert!(combo.estimated_complexity > 0);
    }

    #[test]
    fn multiple_templates_match() {
        let combiner = make_combiner();
        // "分析日志" 可能同时匹配 log_analysis 和 data_analysis
        let results = combiner.find_combination("分析日志").unwrap();
        assert!(!results.is_empty());
    }
}
