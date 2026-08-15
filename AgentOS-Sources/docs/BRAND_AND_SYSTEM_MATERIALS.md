# Brand and system materials

Product copy uses **AgentOS / AgentNet**. Do not label UI with third-party product names as if they were ours.

Login and greeter marks should be transparent (`mark-clear-*`). Do not paste a charcoal square behind the mark.

- UI components: `components/ui/*` in this tree
- Greeter / ISO brand assets: `deploy/desktop-image/desktop-base/src/brand/` plus `apply-login-brand.sh`

If you have the separate brand pack, export transparent marks from that pack and copy them into the greeter brand directory. Do not hard-code a developer laptop path.
