# 改造点 · applications-browser

## 产品定位
- **已安装应用启动器**（macOS「应用程序」/ Launchpad 同类）
- **不是** App Store / AGPK 市场 软件包列表
- **不是** GNOME「设置 → 应用」（那是默认应用/权限）

## Dock（强制）
- 钉在 **文件之后第二位**（`favorites.json`：`agentos-applications.desktop`）
- 禁止只靠设置侧栏发现

## 列表过滤
- 默认隐藏：设置面板、IME 配置、第三方软件/更新入口 等噪声
- AgentOS 产品入口（`agentos-*`）优先排序
- `--include-hidden` 可看全量

## 上游 / 复用
- FreeDesktop `.desktop` + `Gio.AppInfo.get_all()`
- GNOME 应用网格同一真源；本组件提供**固定窗口入口**（Dock 可钉）

## Agent 面
```bash
agentos-applications --list-json
agentos-applications --launch foo.desktop
```

## 与市场边界
| 能力 | 组件 |
|------|------|
| 找已装 App 并打开 | **本组件** |
| 发现/安装新软件 | AGPK 市场（服务面 + 后续 ui 包） |
