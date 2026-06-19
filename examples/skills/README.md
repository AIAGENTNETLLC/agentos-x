# AgentX Demo Skills

5 个内置示范 skill，免费版用户安装 AgentX 后可立刻试用：

| 文件 | Skill | 触发关键词 | 类别 |
|---|---|---|---|
| `file_summary.json` | 文件摘要 | "总结这个文件" / "summarize file" / "看一下 X 文件" | 分析 |
| `task_breakdown.json` | 任务拆解 | "怎么做 X" / "分解任务" / "step by step" | 问题解决 |
| `error_diagnosis.json` | 错误诊断 | "这个错误是什么" / "诊断 X" / "为什么失败" | 问题解决 |
| `shell_safe_dryrun.json` | Shell 干跑 | "试试执行 X" / "dry-run X" / "如果跑 X 会怎样" | 任务执行 |
| `daily_summary.json` | 每日总结 | "今天做了什么" / "summary today" / "回顾今天" | 沟通 |

## 用法

```bash
# 导入所有 demo skill
for f in /opt/agentnet/agentx/examples/skills/*.json; do
    agentx skill import "$f"
done

# 查看已注册 skill
agentx skill list

# 触发 skill（关键词匹配）
agentx tell "总结这个文件 ~/Documents/report.md"
```

## 设计原则

1. **零外部依赖**：所有 skill 步骤只用 runtime 内置 capability（diagnostic / runtime.status / agentx.conversation / agentx.llm.complete）
2. **可观察性**：每个 skill 步骤的 `validation` 字段说明如何验证成功
3. **失败可降级**：每个步骤都有 `fallback`，失败时给 agent 一个替代方案
4. **类似真实业务但不真正接生产**：用户可以拷贝改成自己的 skill 模板

## 学习路径

读完一个 demo skill 文件，用户应该能理解：
- skill 是步骤序列（不是单条命令）
- 每步有 capability binding（不是裸跑）
- 关键步骤标 `critical: true` 失败要 abort，非关键可继续
- 触发关键词 (`trigger_keywords`) 决定 agent 何时召唤这个 skill
