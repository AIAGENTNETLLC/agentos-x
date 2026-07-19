# Patch note · shell/cc-window.c — 禁止 agentos remap 进 System hub

## 要求（历史 fork 行为 · 2026-07-18）

在 `shell/cc-window.c`（或等价 panel list 路由）里：

- **禁止**把 panel id `agentos` 重映射 / 折叠进 `system` hub。
- 侧栏应单独显示 **System Update / 系统更新**（`Categories=Personalization` + `X-GNOME-Settings-Panel=agentos`）。

## 验收

```text
agentos-control-center agentos   → 打开独立 OTA 面板
侧栏可见「系统更新」条目，不消失进「系统」
```

## 实现提示

在任何 `if (g_str_equal (id, "…")) show_system_hub` 类逻辑中显式：

```c
if (g_str_equal (panel_id, "agentos"))
  return; /* never fold into system */
```

具体函数名随 46.0.1 上游微调；合入后在本文件下方追加真实 diff 路径。
