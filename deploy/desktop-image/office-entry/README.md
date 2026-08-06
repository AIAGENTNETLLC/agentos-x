# Office 最小桌面入口（客户面 · full pack）

| 文件 | 装盘路径 | 作用 |
|------|----------|------|
| `net.agentnet.Office.desktop` | `/usr/share/applications/` | 应用网格 **AgentOS Office** |
| `agentos-office-status` | `/usr/local/bin/` | 枚举 L0 基座 + L1 全家桶 + locked/unlocked（调 `GET /api/v1/office/surface` 或降级文案） |

## 烤盘接线（**已 fail-closed** · 2026-08-07）

`build-desktop-iso.sh` **[3]** 段：

```bash
# OFFICE_ENTRY_DIR 默认 = deploy/desktop-image/office-entry
install agentos-office-status → /usr/local/bin/
install net.agentnet.Office.desktop → /usr/share/applications/
# 缺资产 → exit 1
```

- **preflight**：源侧断言上述两文件存在（禁烤无入口盘）
- **self_check**：rootfs 上两路径存在，否则 `self_check` FAIL
- **后端**：`office-suite-api` + unit + 嵌入式 PG 仍为硬依赖（与入口独立）

## 装盘验收指针

见 monorepo `delivery/RUNBOOK_烤盘流程_2026-08-04.md` **§2.7** 验收 **19–23**。

## 非本入口范围

- 完整多屏 GUI / fa-piao 真外联 / 公网 MAIL 真发
- AGPK 市场交付（Office = ISO 预装边界，不进 AGPK-MARKET）
