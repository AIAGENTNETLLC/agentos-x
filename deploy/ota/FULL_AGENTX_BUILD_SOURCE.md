# FULL agentx OTA CLI — sole build source

**kent / OTA 铁律：** 进 OTA/ISO 的 `bin/agentx` 必须是 **FULL** CLI（`upgrade --package` + `--ota-manifest`）。

| 用途 | 路径 |
|------|------|
| **唯一 FULL 编译真源** | 本仓 `AgentOS X/agentos-x`（本机）或宇 `/srv/agentnet-data/src/agentos-x`（`cargo build --release -p agentx-cli`） |
| monorepo `产品线/AGENT X` | 历史镜像；**不以 monorepo 为烤盘/OTA FULL CLI 真源** |
| 已知好产物目录 | `/srv/agentnet-data/dev/target/agentos-x-ota-*-full` 或 `agentos-x-ota-1311-clean` / `agentos-x-ota-1321-full` |

发版前 GATE：`agentx upgrade --help | grep package` 且 `stat -c%s` > 30000000。
