# AGPK — Agent Package 使用说明

AGPK（Agent Package）是 AgentOS X 上 **agent 软件生命周期** 的一等入口，与 **AGIN**（身份）对仗。

## 通道

| 通道 | 含义 |
|---|---|
| 镜像预装 (`preinstall`) | ISO 预装运行时依赖（如浏览器），业务软件默认不焊死 |
| Agent 软件包 (`agent_package`) | 公开构建标准；第三方按标准出包后由 agent/人安装 |

`apt` 风格命令是 **CLI 形态**，不是 Debian 源通道。

## CLI（apt 风格）

```bash
agentx agpk list
agentx agpk show <id>
agentx agpk search <query>
agentx agpk plan /path/to/package
agentx agpk install /path/to/package --approve -y    # -y = 无 AHCP 签时显式确认
agentx agpk remove <id> --approve
agentx agpk verify <id|/path>
agentx agpk validate /path/to/package
agentx agpk pack /path/to/package
agentx agpk scaffold /tmp/my-pkg --id vendor.app --name "My App"
```

## 人审批

- 装 / 升 / 卸需要人确认（会话优先，本机 TTY 兜底：`--local-prompt`）。
- **无敏感级**。
- 包 **没有 AHCP 签名** 时必须显式 `-y` / `--ack-unsigned`（或会话里勾选）。

## Agent 工具名

`agpk.list` · `agpk.show` · `agpk.search` · `agpk.plan` · `agpk.install` · `agpk.upgrade` · `agpk.remove` · `agpk.verify` · `agpk.status`

## 厂商构建包

见公开站点文档（AGPK 构建标准 + AHCP 厂商工程手册）。最小交付物：

- `agpk.json` · `payload/` · `DIGESTS` · `INSTALL` · `UNINSTALL` · 签名区（有签或 `ahcp.signed=false`）

## 故障排查

| 现象 | 处理 |
|---|---|
| `approval_unavailable` | 会话确认或加 `--local-prompt` / 传入 `confirmed` |
| `unsigned_ack_required` | 无 AHCP 签包必须 `-y` |
| `preinstall_immutable` | 平台核心不可卸 |
| `verify_failed` / `invalid_package` | 先 `agpk validate` 检查 DIGESTS 与必交文件 |
