# CC 面板合入

`overlay/panels/agentos/cc-agentos-panel.c` 的 suggested-action 逻辑变更后：

- **必须**重编并装入 control-center L1 payload / 烤盘 CC 步骤
- 仅 AgentOS-Sources OTA **不会**更新该按钮行为

发版 commit body 写：CC L1 rebuild=yes · pin this tip。

---

## 🔴 下一 ISO 发版硬门禁（kent 2026-07-21）

**盘上复现：** 仅有 `gnome-agentos-panel.desktop`，CC 二进制 **未编入** agentos 面板 → 设置里 **看不到「检查更新」**。

| 项 | 要求 |
|----|------|
| **下一正式 ISO** | **必须** L1 重编合入 `overlay/panels/agentos/`（检查 + 立即更新按钮） |
| 断言 | `strings`/gresource 含 panel；`agentos-control-center agentos` 可见按钮 |
| 应急 | standalone `agentos-system-update`（Sources 0.5.0）可并存，**不得**单独冒充 ISO 完成 |
| 真源 | monorepo `delivery/GATE_下一ISO发版_CC_L1合入系统更新panel_2026-07-21.md` |

**未做本项 = 下一 ISO 发版未完成 / 禁止 PASS。**

