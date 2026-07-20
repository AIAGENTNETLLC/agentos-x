# AgentOS Desktop Base · **源码树**（真源）

| 字段 | 值 |
|------|-----|
| 决策 | monorepo `DECISION_AgentOS_X_桌面底座自造与OTA穿透底座_2026-07-20.md` |
| 规则 | **可改别人代码；禁止原封不动复用** |
| 适用 | bake `[2b]` adapt + OTA `base` 穿透 |

## 树结构

```text
src/
  gnome-shell/     # 我方 shell 主题/资源源码（CSS/SVG）→ 覆盖/divert 上游主题路径
  gdm/             # 我方 greeter 配置与 CSS 源码
  session/         # AgentOS 会话定义源码（.session / .desktop）
  schemas/         # glib gschema override 源码
  scripts/         # 合入与 dpkg-divert 工具源码
  patches/         # 相对上游文件的 unified diff（可追溯）
```

## 与「只 apt 装包」的区别

| 上游 | 本树 |
|------|------|
| gnome-shell 包自带 Yaru/默认 CSS | **AgentOS 主题 CSS 源码** 落盘并设为默认 |
| ubuntu.session / gnome.session | **agentos-x.session** 我方会话源码 |
| gdm 默认 greeter | **agentos gdm** 源码配置 + CSS |
| 无产品 gschema | **90_agentos-desktop.gschema.override** 源码 |

二进制 compositor（mutter）本迭代仍用 noble 包；**会话/外观/登录/系统行为源码在本树**，合入时 **divert 替换** 关键上游文件，禁止静默叠一层不改文件。

## 合入

```bash
ROOTFS=... bash src/scripts/apply-source-overlays.sh
# 由 adapt-agentos-desktop-base.sh 自动调用
```
