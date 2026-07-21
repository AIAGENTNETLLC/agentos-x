# ISO bake hook · wallpaper-agentos 0.5.0

## 目标路径（Desktop overlay）

| 本包 | 烤盘 overlay |
|------|----------------|
| `assets/agentos-default.svg` | `usr/share/backgrounds/agentos/agentos-default.svg` |
| `assets/agentos-light.svg` | `usr/share/backgrounds/agentos/agentos-light.svg` |
| `properties/agentos-wallpapers.xml` | `usr/share/gnome-background-properties/agentos-wallpapers.xml` |

## gsettings（装盘后用户会话 / dconf 默认）

```
picture-uri       = file:///usr/share/backgrounds/agentos/agentos-light.svg
picture-uri-dark  = file:///usr/share/backgrounds/agentos/agentos-default.svg
picture-options   = zoom
```

与 `theme-yaru-agentos` 同批：默认 `prefer-dark` → 显示 dark 壁纸。

## 纪律
- OTA 下发本 UI 包 → 同一交付回写 bake overlay（三条铁律）
