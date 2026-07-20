# agentnet-im-app staging

| 字段 | 值 |
|------|-----|
| 产品 | AgentNet IM Desktop **1.0.0** |
| 架构 | **Linux x86_64 ELF only** |
| 源码 | monorepo `产品线/IM产品/代码/clients/linux-desktop` |
| 栈 | `im-desktop-core` + `im-desktop-app` (eframe/egui) |

## 构建（宇）

```bash
cd /srv/agentnet-data/ws/agent-build/im-linux-desktop   # rsync monorepo path
export CARGO_TARGET_DIR=/srv/agentnet-data/ws/agent-build/im-linux-desktop-target
cargo test -p im-desktop-core
cargo build -p im-desktop-app --release
install -m 0755 $CARGO_TARGET_DIR/release/agentnet-im-app \
  …/agentos-x/deploy/desktop-preinstall/usr/bin/agentnet-im-app
file …/agentnet-im-app   # must be ELF x86-64
```

## 禁止

- 将 macOS **Mach-O** 烤进 Linux ISO  
- HTML `avatar-field.html` 作为正式完成态  
- `agentx.html` / WebKit Talk 壳  

`install-im-desktop.sh <rootfs> [binary]` 由 Desktop ISO bake `[3im]` 调用。
