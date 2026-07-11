# AHCP sample · Desktop Chromium / Chrome (**Full**)

Reference adaptation package for AHCP 1.0 — **full desktop browser product**.

## Software

| | |
|---|---|
| Software id | `org.chromium.Chromium` |
| Product | Chromium / Google Chrome (desktop) |
| Badge | **`full`** |
| Features | **78** |
| Uncovered | **0** |
| Implementation | AgentOS X `chrome_tools` + CDP + `$AGENTX_HOME/chrome/` profile store |

## How Full is delivered

| Capability class | Backend |
|---|---|
| Page automation (nav, click, type, evaluate, screenshot, PDF, find, zoom, reader, translate) | Chromium CDP (`chromiumoxide`) |
| Multi-tab / multi-window | Live pages + logical window/tab registry |
| Bookmarks / history / downloads list / extensions / settings / passwords / autofill / profiles | Persistent profile under `$AGENTX_HOME/chrome/profile.json` |
| Downloads start | `curl` to downloads dir + profile tracking |
| Cookies | CDP Network cookies |
| Legacy tools | `browser.*` aliases → `chrome.*` |

## Tool names

Prefer `chrome.*` (AHCP). `browser.*` remains for compatibility.

## Profile path

```
$AGENTX_HOME/chrome/
  profile.json      # bookmarks, history, settings, passwords (0600), …
  downloads/        # chrome.download.start output
```

## Parity tasks

See `parity_tasks` in `ahcp.surface.json` (shipped).
