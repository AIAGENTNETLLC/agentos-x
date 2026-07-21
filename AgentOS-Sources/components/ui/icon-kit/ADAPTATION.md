# 改造点 · icon-kit 0.2.0（大号基座）

## 为何自建
- Ubuntu/Yaru 通用名在 Dock/网格**撞脸**
- AgentOS 产品入口必须 **品牌可辨 + 彼此可分**

## 0.2.0 大号基座
| 项 | 内容 |
|----|------|
| 图标名 | agentx / talk / im / applications / files / browser / settings / term / forgejo / install / **software** / **llm-config** / **system-update** / desktop / control-center + net.agentnet.* 别名 |
| 尺寸 | **48 / 64 / 128 / 256 / 512** 全齐 |
| 映射 | `ICON_MAP.json` 覆盖全部 `agentos-*.desktop` + stock 名归并 |
| 安装 | hicolor + `gtk-update-icon-cache` |
| 再生 | `scripts/generate_icons.py`（Pillow + brand mark） |

## 设计
- 圆角方底 field `#24272C`
- 强调 `#3DF59A`
- 品牌结：`brand/derived/mark-flat-512.png`（不改 logo 像素色）

## 与上游
- **不**替换整套 Yaru；只增补 AgentOS 命名空间
- stock GNOME 应用仍可用各自 Icon=；产品入口强制 kit 名

## 消费方
app-entry-kit · applications-browser · software-manager · agentx-llm-config · dock favorites
