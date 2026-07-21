# 改造点 · lang-zh-CN

## 上游
- Ubuntu `language-pack-zh-hans` / `language-pack-gnome-zh-hans`
- fonts-noto-cjk · ibus-libpinyin

## 0.2.0
- 默认不装 `locales-all`（体积大）；`AGENTOS_LANG_HEAVY=1` 可选
- 安装后把 `gnome-control-center-2.0.mo` 链入 `/opt/agentos-control-center/share/locale`（若存在 fork）
- `apply-user.sh`：ibus 拼音 + CJK document font
- **不是** 系统更新路径；系统升级仍走签名 OTA

## 与 UI 元库
- 侧栏 Name：`settings-shell` i18n overlays
- 面板内部：langpack mo + settings-shell 0.3.2 vendored mo
- OTA 定制串：`settings-panel-system-ota` copy-catalog（须 binary OTA）
