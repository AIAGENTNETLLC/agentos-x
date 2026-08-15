# AgentOS X · base-security（底座安全钉包）

**真源** · bake 与公开 OTA `agentos-base` 同源。

| 文件 | 用途 |
|------|------|
| `sync-pins-from-archive.sh` | **方案 B 真源同步器**：从 Ubuntu archive 查 noble tip，重写 `package-pins.json` |
| `package-pins.json` | 钉死版本（**生成物**，由 sync 脚本写入；勿手编） |
| `apply-base-security.sh` | OTA/bake 应用 |
| `build-ota-artifact.sh` | 打 `agentos-base-*.tar.gz`（默认先跑 sync；`--frozen` 跳过） |
| `install-pinned-in-chroot.sh` | bake chroot 调用封装 |

## 方案 B（v2.2 起）

- `package-pins.env` **已废弃删除**——版本号不再手维护。
- 要钉的包名清单 = `sync-pins-from-archive.sh` 内的 `PIN_*_NAMES` 数组，改这里 + commit。
- 内核 ABI（`linux-image-6.8.0-XXX-generic`）由 `linux-image-generic` 的 Depends 动态解析，不再写死。
- 每次 bake / OTA 打包前都会跑一次 sync（fail-closed）；CI 重现或紧急回滚用 `--frozen`。

## 铁律

- 用户系统升级 = **签名 OTA**，不是 Ubuntu Software Updater。  
- live build host禁止未批准 `apt upgrade`。  
- 验证试装后必须回退基线。  
- sync 必须在有 `apt-get` 的 Debian/Ubuntu 构建机上跑（macOS 仅审阅 diff）。

Spec：monorepo `delivery/SPEC_AgentOS_X_base-security_OTA_NEED_2026-07-18.md`
