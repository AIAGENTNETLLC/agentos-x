# Live View desktop

## Product

| Item | Value |
|------|--------|
| Binary | `apps/agentos-live-view` → `/usr/local/bin/agentos-live-view` |
| Kind | **ELF native** (eframe + egui + OpenGL/glow) |
| Same stack as | `agentos-settings` |
| Desktop | `net.agentnet.LiveView.desktop` |

## Forbidden (not product)

- HTML / `file://` / epiphany / chrome shell
- WebKitGTK / WebView / Electron
- Any “open a webpage and call it viewport”

## Proof on host

```bash
file /usr/local/bin/agentos-live-view          # must say ELF
ldd  /usr/local/bin/agentos-live-view | grep -iE 'webkit|electron' || echo OK_NO_WEBKIT
# running process maps Mesa GL, not libwebkit
grep -i webkit /proc/$(pgrep -f /usr/local/bin/agentos-live-view | head -1)/maps || echo OK_NO_WEBKIT_MAP
grep -i GLX /proc/$(pgrep -f /usr/local/bin/agentos-live-view | head -1)/maps | head
```
