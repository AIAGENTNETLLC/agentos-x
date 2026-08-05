# agentnet-im-app staging

| 字段 | 值 |
|------|-----|
| 产品 | AgentNet IM Desktop（Linux egui） |
| 架构 | **Linux x86_64 ELF only** |
| 源码 | monorepo `产品线/IM产品/代码/clients/linux-desktop` |
| 栈 | `im-desktop-core` + `im-desktop-app` (eframe/egui) |
| 门禁 | `deploy/gates/assert-im-desktop-binary.sh`（**fail-closed**） |

## 🔴 同源铁律（2026-07-30 · 事故钉死）

- 毒包指纹 **md5 `36a8a37ce43c84b5a1baaa17d28af793`**（2026-07-20 冻住、缺 operator Bearer）→ **preflight/bake 硬拒**。
- 能力最低：二进制含 **`has_bearer`**（monorepo ≥ `32827014f`）。
- 若仍 stage 到本目录：必须同目录 **`agentnet-im-app.SOURCE`**：

```text
sha256=<hex>
monorepo_git_sha=<full monorepo commit that built this ELF>
built_utc=<ISO8601>
```

- **优先**：不 stage preinstall，烤盘时 `export IM_DESKTOP_APP_BINARY=` monorepo tip `target/release/agentnet-im-app`。

## 构建（宇 · 数据盘）

```bash
source /etc/profile.d/agentnet-dev.sh
cd /srv/agentnet-data/src/project/产品线/IM产品/代码/clients/linux-desktop
export CARGO_TARGET_DIR=/srv/agentnet-data/dev/caches/cargo-target/im-linux-desktop
cargo test -p im-desktop-core
cargo build -p im-desktop-app --release
APP=$CARGO_TARGET_DIR/release/agentnet-im-app
bash /srv/agentnet-data/src/agentos-x/deploy/gates/assert-im-desktop-binary.sh "$APP"
# 可选 stage（须写 SOURCE）:
# install -m 0755 "$APP" …/desktop-preinstall/usr/bin/agentnet-im-app
# printf 'sha256=%s\nmonorepo_git_sha=%s\nbuilt_utc=%s\n' \
#   "$(sha256sum "$APP" | awk '{print $1}')" "$(git -C /srv/agentnet-data/src/project rev-parse HEAD)" \
#   "$(date -u +%Y-%m-%dT%H:%M:%SZ)" \
#   > …/desktop-preinstall/usr/bin/agentnet-im-app.SOURCE
export IM_DESKTOP_APP_BINARY="$APP"
```

## 禁止

- 将 macOS **Mach-O** 烤进 Linux ISO  
- **无 SOURCE / 毒包指纹** 的匿名 preinstall 冒充 tip 同源  
- HTML `avatar-field.html` 作为正式完成态  
- `agentx.html` / WebKit Talk 壳（2026-08-06 已全链路删除）
- 修 monorepo 登录却不重编不换盘仍标 ISO PASS  

`install-im-desktop.sh <rootfs> [binary]` 由 Desktop ISO bake `[3im]` 调用。
