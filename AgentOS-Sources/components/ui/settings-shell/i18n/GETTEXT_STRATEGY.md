# Settings shell · gettext / 中文覆盖策略

## 事实

| 层 | 手段 | 覆盖 |
|----|------|------|
| 侧栏面板 **Name/Comment** | 本包 `i18n/zh_CN/*.desktop` overlay（28 面板） | **Wave B 已完成** |
| 面板 **内部** UI 字符串 | upstream `gnome-control-center` gettext + AgentOS fork `.mo` | 部分仍 EN（fork 未全量 po） |
| 系统更新面板 | desktop Name=系统更新 + 状态机 copy 中英 | 契约 0.4.0 |

## 策略（不从零翻整站）

1. **优先** desktop Name/Comment 覆盖（本元库已做）— 侧栏可发现性。
2. **再** 对 AgentOS 定制面板（`agentos` OTA）维护中英契约与 binary 内嵌文案；OTA 包改文案须回写 control-center bake。
3. **可选** 抽取 EN residual：在现机 `LANGUAGE=zh_CN.UTF-8` 打开各面板，截图/字符串清单进 `i18n/CHECKLIST.json` residual 区。
4. **禁止** 为了中文再包一层反人类 Web 壳。

## Residual string collection (desktop host)

```bash
# 侧栏
ls /opt/agentos-control-center/share/applications/gnome-*-panel.desktop
# gettext domain
ls /opt/agentos-control-center/share/locale/zh_CN/LC_MESSAGES/ | head
```

## 完成定义（M12）

- [x] 28 panel desktop zh_CN Name
- [x] live build host侧栏 overlay 证据（2026-07-18 · RESIDUAL_EN_EVIDENCE）
- [x] install **禁止** 外部包管理器 装 g-c-c 覆盖 AgentOS fork（0.3.1）
- [x] control-center 面板内部 gettext zh_CN `.mo` 注入 LOCALEDIR（0.3.2 · upstream langpack vendored）
- [ ] AgentOS 定制 OTA 面板 binary 内嵌字符串全中文（随公开 OTA）
- [ ] OTA 面板按钮/状态行全中文（binary 随公开 OTA）
- [ ] residual 截图进 `docs/surveys/`（可选）
