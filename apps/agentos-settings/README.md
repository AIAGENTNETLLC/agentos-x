# agentos-settings

AgentOS X **原生系统设置**（产品入口）。

- **不是** GNOME/Ubuntu Control Center，**不是** fork 改造线。
- 决策：`delivery/DECISION_AgentOS_X_原生设置面板_弃用UbuntuCC改造_2026-07-30.md`
- SPEC：`delivery/SPEC_AgentOS_X_原生设置面板_2026-07-30.md`

## 构建（宇 · 数据盘）

```bash
source /etc/profile.d/agentnet-dev.sh 2>/dev/null || true
export PATH=/srv/agentnet-data/dev/bin:$PATH
export CARGO_TARGET_DIR=/srv/agentnet-data/dev/caches/cargo-target/agentos-settings
cd /srv/agentnet-data/src/agentos-x
cargo build --release -p agentos-settings
install -D -m 755 "$CARGO_TARGET_DIR/release/agentos-settings" \
  /usr/local/lib/agentos-x/agentos-settings
# 启动器：deploy/desktop-image/settings-launcher/agentos-settings → /usr/local/bin/agentos-settings
```

## 运行

```bash
agentos-settings
# or
/usr/local/lib/agentos-x/agentos-settings
```

系统更新页需要 `agentos-updated` 在跑（`systemctl status agentos-updated`）。
