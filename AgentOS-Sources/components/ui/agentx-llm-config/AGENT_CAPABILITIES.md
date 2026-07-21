# AGENT_CAPABILITIES · org.agentnet.agentos-x.llm-config.ui

## 是什么
系统**预装不可卸**的 LLM 配置 UI（AGPK ui 包）。人打开「模型配置」应用；agent 用 `llm.config.*` 命令。

## 不是什么
- **不是** `agentx.html` / Talk Web 壳  
- **不是** 可从市场卸掉的普通应用  
- **不**直写 `llm.json`（只调 agentx-api / CLI）

## 人
```bash
agentos-llm-config
```

## Agent
```text
agpk.invoke llm.config.open_ui
agpk.invoke llm.config.status
agpk.invoke llm.config.list
agpk.invoke llm.config.switch  profile_id=deepseek
```

## 契约
- monorepo `delivery/SPEC_AgentOS_X_LLM配置优化_CCSwitch对标_后端UI分工_2026-07-19.md`
- `delivery/DECISION_禁止HTML_Talk壳_LLM配置走AGPK_UI预装_2026-07-19.md`
