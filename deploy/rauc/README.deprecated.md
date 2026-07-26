# deploy/rauc/ — DEPRECATED（v2.2 起）

> **2026-07-26 · 方案 v2.2 起 RAUC / A/B 槽位管理方案整体废弃。**

## 现状

新方案 = **单槽位 + btrfs 快照 + 独立 recovery 分区**（替代 A/B 槽位 + RAUC）。
设计文档：[`docs/DESIGN-reinstall-upgrade-v2-single-slot-snapshot.md`](../docs/DESIGN-reinstall-upgrade-v2-single-slot-snapshot.md)

## 仍有效的文件

| 文件 | 说明 |
|------|------|
| `grub-single.cfg.tmpl` | **v2.2 新增** · 单槽位 GRUB 配置模板（保留） |

## 已废弃（保留仅为考古/回滚参考，新发版不得在新代码路径中引用）

| 文件 | 原用途 | 废弃原因 |
|------|--------|----------|
| `create-bundle.sh` | RAUC bundle 打包入口 | OTA 改 D-Bus 状态机（agentos-updated） |
| `firmware-update-policy.sh` | 固件更新策略 | RAUC 废弃 |
| `generate-system-conf.sh` | RAUC system.conf 生成 | RAUC 废弃 |
| `grub-slot.cfg.tmpl` | A/B 槽位 GRUB 模板 | 改单槽位 → `grub-single.cfg.tmpl` |
| `key-rotation.sh` | RAUC 签名 key 轮换 | RAUC 废弃 |
| `manifest.raucm.tmpl` | RAUC bundle manifest 模板 | RAUC 废弃 |
| `rauc-key-setup.sh` | RAUC X.509 签名 key 生成 | RAUC 废弃 |
| `secure-boot-profile.sh` | Secure Boot 链配置 | RAUC 废弃（如未来启用 Secure Boot，单独重做） |
| `setup-grub-ab.sh` | A/B 槽位 GRUB 切换 | 改单槽位 + boot_fallback |
| `signing-config.json` | RAUC 签名分层配置 | RAUC 废弃（JSON 不能加注释，在此标注） |

## 迁移路径

- **GRUB 配置**：`grub-slot.cfg.tmpl` → `grub-single.cfg.tmpl`（去掉 slot 切换，加 boot_fallback + recovery 入口）
- **OTA 签名**：RAUC 自带签名 → agentos-updated D-Bus 状态机内的签名校验
- **回滚**：RAUC slot 切换 → btrfs 快照回滚（recovery 分区触发）

## 引用清理

**2026-07-26 收口：** preflight **P12** 与 autoinstall **默认单槽**（`install-to-disk.sh`）；RAUC/A/B 产物仅 warn/可选，**不再 hard-fail 出盘**。  
`build-desktop-iso.sh` 仍可 *可选* 拷贝遗留 A/B 脚本到 rootfs（诊断），主装盘与 ship 门禁不依赖本目录。
