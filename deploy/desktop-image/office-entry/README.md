# Office 最小桌面入口（P5）

- `net.agentnet.Office.desktop` → 应用菜单
- `agentos-office-status` → 查 health / 锁态说明

## 烤盘接线（build-desktop-iso）

建议在 productize 阶段：

```bash
install -D -m 755 office-entry/agentos-office-status "$ROOTFS/usr/local/bin/agentos-office-status"
install -D -m 644 office-entry/net.agentnet.Office.desktop \
  "$ROOTFS/usr/share/applications/net.agentnet.Office.desktop"
```

本批代码交付资产；正式 ISO 合入需 bake 脚本 install 一行（可下批 OTA/ISO）。
