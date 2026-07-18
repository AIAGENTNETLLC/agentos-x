# DEPRECATED — not AgentOS X Desktop product path (2026-07-18)

kent decision: **废 COSMIC 产品底座**.

- Desktop product UI = `agentx-api` `/agentx/` + launcher `agentos-agentx`
- Desktop bake = Ubuntu desktop-minimal (GNOME), **not** cosmic-comp/panel/applet
- This crate remains only for historical reference / optional experiments
- **Must not** be required by `deploy/desktop-image/build-desktop-iso.sh`
- **Must not** be installed as product AgentX surface

See monorepo:
- `delivery/DECISION_AgentOS_X_Desktop_废COSMIC_改Ubuntu套件底座_2026-07-18.md`
- `delivery/PLAN_AgentOS_X_Desktop_Ubuntu桌面系统_全量交付_2026-07-18.md`
