# agentos-settings

AgentOS X **原生系统设置**（产品入口）。

- **不是** GNOME/Ubuntu Control Center，**不是** fork 改造线。
- 决策：`delivery/DECISION_AgentOS_X_原生设置面板_弃用UbuntuCC改造_2026-07-30.md`
- SPEC：`delivery/SPEC_AgentOS_X_原生设置面板_2026-07-30.md`
- 跨 OS IA：`delivery/ANALYSIS_AgentOS_X_设置面板_跨OS信息架构_2026-07-30.md`

## include-now 侧栏（均有 host 适配，非占位）

| 页 | 后端 | 至少一处控制 |
|----|------|--------------|
| 系统更新 | UpdateManager D-Bus | 检查 / 立即更新 |
| 网络 | nmcli | Wi‑Fi / networking 开关 |
| 蓝牙 | bluetoothctl / rfkill | 电源开关 |
| 显示 | xrandr / wlr-randr | 下一分辨率 |
| 声音 | pactl / wpctl | 音量 / 静音 |
| 电源 | UPower / sysfs | suspend |
| 外观 | gsettings | 浅色/默认/深色 |
| 日期与时间 | timedatectl | NTP / 时区 |
| 语言与区域 | localectl | set-locale |
| 用户 | getent/passwd | passwd |
| 关于 | version 戳 · uname | 刷新 |

后端缺失时展示诚实错误，不打开 Ubuntu 设置。

## 构建（宇 · 数据盘）

```bash
source /etc/profile.d/agentnet-dev.sh 2>/dev/null || true
export PATH=/srv/agentnet-data/dev/bin:$PATH
export CARGO_TARGET_DIR=/srv/agentnet-data/dev/caches/cargo-target/agentos-settings
cd /srv/agentnet-data/src/agentos-x
cargo build --release -p agentos-settings
install -D -m 755 "$CARGO_TARGET_DIR/release/agentos-settings" \
  /usr/local/lib/agentos-x/agentos-settings
```

## 测试

```bash
cargo test -p agentos-settings
# pure parse fixtures for each host adapter + OTA mappers + include-now sidebar IDs
```
