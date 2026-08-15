# agentos-mutter

**AgentOS 自建合成器包**（长期 **不** 跟 Ubuntu `mutter` deb 作产品真源）。

| 字段 | 值 |
|------|-----|
| 决策 | monorepo `delivery/DECISION_AgentOS_X_自建mutter与gnome-shell包_2026-07-20.md` |
| 包名 | `agentos-mutter` |
| 上游原材料 | GNOME mutter（noble 对齐 major） |
| 编译 | **Linux build-host data disk only** `scripts/build-deb.sh` |

## 状态

| 阶段 | 状态 |
|------|------|
| 仓骨架 / debian 模板 / bootstrap 脚本 | **本提交** |
| 上游源码 tree / 首包 deb | **pending bootstrap on the build host** |
| 产品 bake 只 pin 本包 | **待首包** |

## 布局

```text
UPSTREAM.md          上游版本与许可证
patches/             我方 patch（series）
debian/              包元数据（Package: agentos-mutter）
scripts/
  bootstrap-from-upstream.sh
  build-deb.sh
```

## 禁止

- 用 `apt install mutter` 冒充本包已交付  
- 在 Mac 上宣称 deb 构建完成  
- 未批系统版本号上 CDN  
