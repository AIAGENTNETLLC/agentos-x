# 模型配置 · AGPK UI 预装（不可卸）· 0.8.0

桌面级 桌面体验（Gtk4 + libadwaita）。

```bash
sudo sh install.sh
agentos-llm-config          # GUI
agentos-llm-config --status
agentos-llm-config --version
```

## UI

| 区域 | 行为 |
|------|------|
| 顶栏 | 当前启用状态 Banner · 添加配置 · 刷新 |
| 左 | 供应商预设列表，一点添加 |
| 右 | 我的配置卡片：启用 / 登录·登出 / 测试 / 删除 |
| OAuth | 大号配对码 · 复制 · 浏览器打开 · 等待授权动画 · poll |

xAI / OpenAI **零 env**；禁止向用户要 `client_id`。  
**禁止** `agentx.html` Talk 壳。
