# AgentOS X · base-security（底座安全钉包）

**真源** · bake 与公开 OTA `agentos-base` 同源。

| 文件 | 用途 |
|------|------|
| `package-pins.env` / `package-pins.json` | 钉死版本 |
| `apply-base-security.sh` | OTA/bake 应用 |
| `build-ota-artifact.sh` | 打 `agentos-base-*.tar.gz` |
| `install-pinned-in-chroot.sh` | bake chroot 调用封装 |

## 铁律

- 用户系统升级 = **签名 OTA**，不是 Ubuntu Software Updater。  
- 宇现机禁止未批准 `apt upgrade`。  
- 验证试装后必须回退基线。  

Spec：monorepo `delivery/SPEC_AgentOS_X_base-security_OTA_NEED_2026-07-18.md`
