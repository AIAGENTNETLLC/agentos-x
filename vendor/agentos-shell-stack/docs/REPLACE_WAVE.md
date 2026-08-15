# 替换波次 · 桌面栈一次收口

| 字段 | 值 |
|------|-----|
| 日期 | 2026-07-20 |
| 原则 | 没有原材料就造；该替换就替换；完成=产品盘跑我方件 |

## DoD（产品态）

- [x] 包名 `agentos-mutter` / `agentos-gnome-shell` + versioned Provides
- [x] package-set **product** 默认（禁 apt 装 Ubuntu mutter/gnome-shell）
- [x] OTA `base/pool` 含 shell deb（REQUIRE_SHELL_POOL=1）
- [x] `base-apply` → `apply-shell-stack-from-pool.sh` 替换运行时
- [x] bake `install-agentos-desktop-base.sh` product 路径
- [ ] **kent 批号**后 CDN latest + 双轨 ISO 上传（W6）

## 原材料

| 步 | 命令(build host) |
|----|------------|
| bootstrap | `vendor/agentos-mutter/scripts/bootstrap-from-upstream.sh`（及 gnome-shell） |
| pack | `vendor/agentos-shell-stack/scripts/pack-agentos-shell-stack.sh` |
| 制品 | `$AGENTOS_DATA/debs/agentos-shell-stack/*+agentos.N.deb` |

## 禁止

- 产品路径 `apt install mutter gnome-shell`
- stamp-only OTA 冒充 shell 已替换
- live build host长期留测装不回退
