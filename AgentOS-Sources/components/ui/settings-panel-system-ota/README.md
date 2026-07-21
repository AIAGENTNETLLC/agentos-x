# settings-panel-system-ota · 0.4.7

AgentOS **系统更新**（签名 OTA）。

## 唯一人入口

**设置 → 系统更新**（`agentos-control-center agentos`）

**不是：** 设置里其它更新入口。

## 安装

```bash
sudo sh install.sh
# or
sudo bash scripts/install-all-ui.sh
```

安装时会：

1. 装 helpers：`agentos-ota-{status,check,apply}`
2. 装侧栏 `gnome-agentos-panel.desktop`（Name=系统更新）
3. 跑 `hide-system-panel-ota-group.sh` 藏 System hub 残留 OTA 按钮
4. 落盘 `overlay/cc-system-panel.ui` 供 control-center 重编

## OTA 发版注意

| 层 | 要求 |
|----|------|
| 元库 | 本包 ≥ 0.4.7（含 install 修复） |
| 设置壳 | 应用本包 overlay **或** apply 后执行 hide |
| 第三方更新面 | `shell-chrome-gnome` mask 仍要在齐套包里 |

See `ADAPTATION.md` · monorepo `DECISION_系统更新仅AgentOS源_2026-07-19.md`.
