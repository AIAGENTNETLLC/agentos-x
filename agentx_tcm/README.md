# agentx_tcm — Mini-TCM 本地记忆中介

**T1 复制 · 解耦上游 · 小型化 · T1 smoke 已通过**

## 来源

从 `LLMCONECT/models/tcm`（kent 自研时间认知模型 TCM/LLMCONECT）T1 复制。
- 已解耦：所有 import 均为包内相对 import，不依赖 `/Users/kentlee/LLMCONECT` 路径，self-contained。
- 已修复：原始源码中 `Optional` 延迟 import（在文件末尾）的问题，移至顶部。
- 已修复：`event_encoder` 输出维度适配（per-token 3D 输出，temporal_dynamics 折叠到最后步 `[:,-1,:]`）。

## Mini-TCM preset

`config.py` 里的 `mini_tcm_config()` 函数返回面向当家镜像 CPU 本地推理的轻量配置：

| 参数 | 全量默认 | Mini preset |
|---|---|---|
| vocab_size | 128000 | 1024（smoke 用） |
| hidden_size | 2048 | 256 |
| num_layers | 12 | 2 |
| event_dim | 512 | 64 |
| state_dim | 1024 | 128 |
| memory_dim | 512 | 64 |
| prediction_dim | 512 | 64 |
| max_episodic_memories | 4096 | 64 |
| max_semantic_memories | 8192 | 64 |
| max_procedural_memories | 2048 | 32 |
| max_value_memories | 1024 | 32 |
| max_counterexample_memories | 2048 | 64 |
| num_state_heads | 8 | 2 |
| num_memory_heads | 8 | 2 |
| Total params | ~(large) | **2.47M** |

## 目录结构

```
agentx_tcm/
├── config.py              # TCMConfig + mini_tcm_config()
├── __init__.py
├── model/                 # TCMModel + 各子模块
│   ├── tcm_model.py
│   ├── event_encoder.py
│   ├── state_constructor.py
│   ├── temporal_dynamics.py
│   ├── memory_field.py
│   ├── prediction_generator.py
│   ├── action_selector.py
│   ├── feedback_integrator.py
│   └── consolidation.py
├── training/              # Trainer + Loss + Data
│   ├── trainer.py
│   ├── losses.py
│   ├── data.py
│   ├── pipeline.py
│   ├── collector.py
│   ├── sandbox.py
│   └── evaluator.py
├── inference/             # Runtime
│   └── runtime.py
├── deploy/                # Distributed + cluster config
│   ├── distributed.py
│   └── cluster_config.py
└── scripts/
    └── verify_mini_tcm.py  # T1 smoke：forward + tiny train
```

## 验证（T1 smoke）

```bash
# 在 project-agentx worktree 根下
source .venv-tcm/bin/activate
python "产品线/AGENT X/代码/agentx_tcm/scripts/verify_mini_tcm.py"
```

T1 smoke 结果（本机 macOS CPU，torch 2.8.0）：
- forward：logits (2,1024)，current_state (2,128)，activated_memory (2,64)，25 个输出 key 全部正常
- tiny train：total_loss ≈ 7.20，language_modeling + action_selection + energy_time_cost 三路 loss 均有值

## 路线图

| 里程碑 | 说明 |
|---|---|
| **T1（本文件·已完成）** | 复制 + 解耦 + Mini-TCM + forward/tiny-train smoke |
| T2 | 接记忆中介：入口提取（event 入 → TCM encode → memory write）+ 出口摘要（memory retrieve → 摘要生成） |
| T3 | 真实训练：AgentX 事件流数据 + 完整训练循环 + checkpoint |
| T4 | candle-rs Rust 重写：当家镜像纯净 Rust 推理，去除 Python 依赖 |
