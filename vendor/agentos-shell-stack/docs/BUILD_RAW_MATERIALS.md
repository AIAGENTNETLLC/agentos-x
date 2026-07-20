# Shell 栈 · 原材料 / 依赖（产品规则）

## 原则（kent）

| 规则 | 含义 |
|------|------|
| **没有原材料就自己造** | compositor/shell 运行时包 = **agentos-mutter / agentos-gnome-shell** |
| **该替换就替换** | 产品盘禁止以 Ubuntu `mutter`/`gnome-shell` 为运行时所有者 |
| **禁止展示别人的产品信息** | 登录屏 / pixmaps / plymouth logo → **AgentOS brand**，不是 Ubuntu logo |

## 两类依赖（别混）

| 类型 | 是什么 | 从哪来 |
|------|--------|--------|
| **构建工具链** | meson、ninja、gcc、pkg-config | Ubuntu noble **技术底座** apt（仅编译机，不是产品身份） |
| **产品运行时原材料** | libmutter、gnome-shell 本体 | **我方 deb**（先编 agentos-mutter → dpkg -i → 再编 agentos-gnome-shell） |

**禁止**：编 gnome-shell 时指望「系统上临时还装着 Ubuntu libmutter」当长期方案。  
**正确**：pack 脚本在 mutter deb 打出后 **立刻 dpkg -i 我方 mutter**，再 meson shell。

## 编包顺序（宇）

```text
1) apt-get source mutter / gnome-shell   # 源码 tarball 原材料（可缓存，非产品身份）
2) meson build agentos-mutter → deb
3) dpkg -i agentos-mutter_*.deb          # 我方运行时进编包机
4) meson build agentos-gnome-shell → deb # 链到我方 libmutter
5) install 两包 + apply-login-brand.sh   # 登录 logo 一并替换
```

## 登录品牌

| 脚本 | 作用 |
|------|------|
| `desktop-base/src/scripts/apply-login-brand.sh` | dconf greeter logo + 覆盖 ubuntu-logo / vendor-logos / plymouth |

装 shell 后 **必须** 跑 adapt / apply-login-brand，否则密码界面仍可能是 Ubuntu。

## 缓存源码（避免每次现下）

```text
/srv/agentnet-data/dev/debs/agentos-shell-stack/work/mutter-*/
/srv/agentnet-data/dev/debs/agentos-shell-stack/work/gnome-shell-*/
```

可 rsync 保留 work 树；**不要**把 Ubuntu 二进制当产品交付。
