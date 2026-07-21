# Session / GDM / Extension Depends matrix (L3-01..03)

| 组件 | 产品策略 | 依赖如何满足 |
|------|----------|--------------|
| **gdm3** | **保留 Ubuntu gdm3**（不自建 agentos-gdm 于本波次） | `Depends: gnome-shell (>= …)` → **versioned Provides** on `agentos-gnome-shell` |
| **ubuntu-session** / gnome-session | 保留 Ubuntu 包 | 同上 Provides |
| **agentos-mutter** | 产品合成器 | Conflicts/Replaces Ubuntu mutter 栈 |
| **agentos-gnome-shell** | 产品 Shell | Conflicts/Replaces gnome-shell + gnome-shell-common；`Provides: gnome-shell (= $VER), gnome-shell-common (= $VER)` |
| **extensions** (dock/appindicator/ding/tiling) | 清单 pin Ubuntu 扩展 | Depends `gnome-shell (>= 45~) (<< 47~)` 由 versioned Provides 满足 |
| **agentos-x.session** | 源码 overlay | `desktop-base/src/session` |
| **gnome-session@agentos-x.target.d** | **强制** `Requires=org.gnome.Shell.target` | 缺则 session 绿、Shell 死、黑屏；对齐 `gnome-session@ubuntu.target.d` |
| **gnome-shell modes/** | **强制** `modes/agentos.json` (+ ubuntu.json 兼容) | `agentos-gnome-shell` Replaces `gnome-shell-common` 却未带 modes → `GNOME_SHELL_SESSION_MODE=*` 黑画面（fb 实测全黑） |
| **NetworkManager** | **强制** ethernet 纳管 conf + 默认有线 DHCP profile | 仅 package-set NM 包 → 设置面板有线异常；见 `src/network-manager/` |

## Install order (product)

1. Purge Ubuntu `mutter*` / `gnome-shell*`  
2. `dpkg -i agentos-mutter_*.deb agentos-gnome-shell_*.deb`  
3. `apt-get install gdm3 ubuntu-session` **without** `--force-depends`  
4. Install extensions from package-set  

## Forbidden

- Product path: `apt install mutter gnome-shell` as compositor/shell owners  
- `dpkg --force-depends` as permanent delivery  
- Mixing Ubuntu `gnome-shell` ii with agentos-gnome-shell  

## Evidence commands

```bash
dpkg -l agentos-mutter agentos-gnome-shell gdm3
dpkg -l mutter gnome-shell   # should not be ii in product mode
dpkg-deb -I agentos-gnome-shell_*.deb | grep Provides
```
