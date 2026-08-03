# AgentOS Settings

AgentOS X 原生系统设置面板（Rust + egui 0.29.1 vendored）。**不是** gnome-control-center 分叉。

- 二进制：`/usr/local/lib/agentos-x/agentos-settings`（桌面入口 agentos-settings.desktop）
- 设计体系唯一真理：[`docs/design/AGENTOS_X_Settings_UI设计体系_2026-08-04.md`](../../docs/design/AGENTOS_X_Settings_UI设计体系_2026-08-04.md) — 改 UI 前必读
- 决策背景：delivery/DECISION_AgentOS_X_原生设置面板_弃用UbuntuCC改造_2026-07-30.md

## 30 秒上手

```bash
# 仓根（agentos-x/）
cargo test -p agentos-settings            # 单测（97+，全绿才算完）
cargo build --release -p agentos-settings # 出二进制
```

改完 UI 必须过宇机真机截图验收（双 chrome 模式 × 1280×800 / 1920×1080），截图前确认显示号（`:0`/`:1` 会变）。

## 架构地图（src/）

| 文件 | 职责 |
|---|---|
| `main.rs` | App 骨架：侧栏 IA、页面分发、Poller 接线、apply_poll 差分落槽 |
| `pages/*.rs` | **每页一文件**（13 页），`impl SettingsApp` 跨模块拆分；`overview.rs` 是模板 |
| `poll.rs` | 后台轮询：每 PollTarget 一 worker 线程，间隔表 2s（跟手）→30s（慢变量），失败退避 8s |
| `host/*.rs` | 系统探测/动作层（gsettings/pactl/xrandr/NM/BlueZ…），**唯一允许阻塞的地方** |
| `theme.rs` | 设计令牌 2.0：双模式调色板 `tokens_for()`、字号五档、间距 4 基数、基础件 |
| `ui_kit.rs` | 12 件组件（switch/segmented/section_card/list_row/combo_row/slider_row…） |
| `ui_icons.rs` | 31 枚代码自绘图标（24 网格 1.5px 描边，零外部资产） |
| `i18n.rs` | zh/en 双语键，`t(L, key)` 取用，新键必须双语同步 |
| `ota_logic.rs` | OTA JSON → UI 视图纯函数（WireMock 可测） |
| `search_index.rs` | 页内搜索 + 相关页联动索引 |

数据流（背下来就不会写错）：

```
poll worker（可阻塞）→ mpsc → update() drain → apply_poll（PartialEq 差分）→ panels 缓存 → 页面渲染
用户动作 → host::set_*（回读校验）→ apply_msg → poller.kick 立即补探测
```

## 铁律速记（详见设计文档 §0）

1. 零外部资产 / 零第三方组件 / 零裸色值（走 `tokens_for`）
2. **零刷新按钮**——数据轮询保活；**UI 线程零阻塞**（E-9：页面禁止直接 `host::probe_*`）
3. 零裸技术字符串上桌（P3：设备名/接口名必须 host 层映射人话）
4. 枚举用 `combo_row` 不用循环盲按（P5）；二态用 `switch`；pill 只放 2-4 字
5. 滑块必须拖动守卫（拖中不回写，松手 `kick` 补同步）
6. egui vendor 含 E-12 IME 补丁，禁换回 crates.io 版；改 vendor 后 touch 源码强制重编
7. gsettings/dconf **写**必须走 `run_cmd_session`（ssh 裸 env 启动时兜底注入会话总线，生产零开销直通）；读可 `run_cmd`

## 新页面 9 步（设计文档 §9 完整版）

1. `Page` enum 六处补齐 → 2. i18n 双键 → 3. `pages/xxx.rs` 按骨架拼件 → 4. `pages/mod.rs` 注册 + 根分发 → 5. `PanelCache` 槽 + `PollTarget` 变体 + `apply_poll` 分支 + host `probe_*` → 6. 滑块守卫/枚举 combo/二态 switch → 7. 相关设置 chips → 8. P3/P4/P5 三查 → 9. test + build + 宇机截图

## 宇机热装纪律

```bash
# 源码同步（宇 /srv/agentnet-data/dev/repos/agentos-x 是 rsync 树，非 git 仓）
rsync -az --delete --exclude target --exclude .git apps/agentos-settings/ example-server-01-root:/srv/agentnet-data/dev/repos/agentos-x/apps/agentos-settings/
# 宇上构建（工具链在数据盘 caches）
ssh example-server-01-root 'export PATH=/srv/agentnet-data/dev/caches/rustup/toolchains/stable-x86_64-unknown-linux-gnu/bin:$PATH CARGO_HOME=/srv/agentnet-data/dev/caches/cargo-home; cd /srv/agentnet-data/dev/repos/agentos-x && cargo build --release -p agentos-settings'
# 换装：先杀占用进程（否则「文本文件忙」），旧件留 .bak
ssh example-server-01-root 'pkill -u agentx -xf /usr/local/lib/agentos-x/agentos-settings; cp -a /usr/local/lib/agentos-x/agentos-settings /usr/local/lib/agentos-x/agentos-settings.bak-$(date +%Y%m%d%H%M%S); cp target/release/agentos-settings /usr/local/lib/agentos-x/agentos-settings'
```

**严禁** `gnome-shell --replace` 类 shell 级实验（2026-08-04 教训：搞挂 X 会话逼用户手动重启）。热装只换用户态二进制。

## 测试约定

- 纯函数（解析/映射/格式化）必须 `#[test]` 钉死，回归 bug 先写测试再修
- host 层纯解析（如 `parse_color_scheme`、`wallpaper_display_name`）与 UI 分离，UI 只调纯函数的结果
- 提交门禁：`cargo test` + `cargo build --release` 双绿；你引入的 warning 清零
