# Live View desktop

## Product

| Item | Value |
|------|--------|
| Binary | `apps/agentos-live-view` → `/usr/local/bin/agentos-live-view` |
| Kind | **ELF native** (eframe + egui + OpenGL/glow) |
| Same stack as | `agentos-settings` |
| Desktop | `net.agentnet.LiveView.desktop` |
| Bake step | `build-desktop-iso.sh` **`[3lv]`** fail-closed |
| **tip floor (next bake)** | agentos-x **`≥ f99f74c`** · RUNBOOK §2.9 · `delivery/烤盘汇报.md` |

## Forbidden (not product)

- HTML / `file://` / epiphany / chrome shell
- WebKitGTK / WebView / Electron
- Any “open a webpage and call it viewport”
- Hand-writing `/opt/agentx/live_view/**/graph.json` as the only “done” path (use `view.set_scene` conveniences)

## FULL nodes (tip f99f74c+)

table · markdown · document · image · video · progress · diff · ask_bar  
Tools: `view.set_scene` / `patch` / `get` / `ask` / `last_interaction` — conveniences for document & video.

## Proof on host

```bash
file /usr/local/bin/agentos-live-view          # must say ELF
ldd  /usr/local/bin/agentos-live-view | grep -iE 'webkit|electron' || echo OK_NO_WEBKIT
# running process maps Mesa GL, not libwebkit
grep -i webkit /proc/$(pgrep -f /usr/local/bin/agentos-live-view | head -1)/maps || echo OK_NO_WEBKIT_MAP
grep -i GLX /proc/$(pgrep -f /usr/local/bin/agentos-live-view | head -1)/maps | head
curl -sS http://127.0.0.1:18086/api/v1/ax/live-view/active | head -c 200
# video frames (optional): /opt/agentx/runtime/ffmpeg/bin/ffmpeg
```
