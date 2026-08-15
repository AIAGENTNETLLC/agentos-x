# Upstream · mutter → agentos-mutter

| 项 | 计划起点（可随首 bootstrap 修订） |
|----|----------------------------------|
| 项目 | mutter（GNOME） |
| 对齐 | Ubuntu noble / GNOME 46 线 |
| 许可证 | GPL-2.0-or-later（以源码 COPYING 为准） |
| 获取 | on the build host `apt-get source mutter` 或 GNOME 官方 tag tarball |
| 产品包名 | **agentos-mutter**（不发布为 Ubuntu `mutter`） |

## 版本策略

- deb 版本：`{upstream}+agentos.{N}`（例 `46.2-0ubuntu1+agentos.1` 需 bootstrap 后钉死）  
- **系统** `agentx-runtime` X.Y.Z：**每次 kent 批准**，与 deb 版本分开记账  

## 变更记录

| 日期 | 说明 |
|------|------|
| 2026-07-20 | 决策落盘；仓骨架；尚未 vendoring 完整源码树 |
| 2026-07-20 | 首包/补齐：`46.2-1ubuntu0.24.04.16+agentos.3` fat deb · versioned Provides · build host `apt-get source mutter` bootstrap |
