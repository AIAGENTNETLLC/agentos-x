# Live View desktop assets

- **Product binary**: `apps/agentos-live-view` → `/usr/local/bin/agentos-live-view` (**ELF**, eframe/egui).
- **Desktop entry**: `net.agentnet.LiveView.desktop` → Exec that binary.
- **`index.html`**: **deprecated / debug only**. Must not be installed as the product viewport. Opening HTML in a browser is not Live View delivery.

Install (hot / bake):

```bash
install -m 0755 target/release/agentos-live-view /usr/local/bin/agentos-live-view
install -m 0644 net.agentnet.LiveView.desktop /usr/share/applications/
```
