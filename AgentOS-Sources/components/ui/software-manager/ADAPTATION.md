# 改造点 · software-manager

## 产品边界
- 装新软件 = AGPK + share 发现
- 依赖服务面 A1–A10（`agentx agpk plan/install/list/...`）
- 不调用 `agentx market`（capability 目录，另一条线）

## 人 UI
- 市场 Tab：list-options 解析（text+JSON 双输出）
- 已装 Tab：agpk list
- 安装：确认对话框 + `--approve -y`（未签名包）

## Agent
同一套命令走 `agentx agpk`，本包只是人入口。
