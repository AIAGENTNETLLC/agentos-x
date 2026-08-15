# AgentOS Sources (in-tree)

This directory is part of the AgentOS X git tree. It is not a separate repository.

## Contents

| Pack class | Path | Examples |
|---|---|---|
| Language packs | `lang/` | `lang-zh-CN` |
| Tool / OS components | `components/` | Ubuntu base tools, build-essential, rust/node meta |
| System UI | `components/ui/` | settings shell, dock, theme, app entries |
| Catalog | `catalog/` | index |

Install helpers live in each component plus `scripts/install-all-ui.sh`.

## What is not here

| Artifact | Where it lives |
|---|---|
| Desktop / Server ISO | downloads CDN · built from `deploy/` |
| Signed system updates | downloads CDN `…/ota/` |
| control-center binary | built in this repo and packed with the update |
| Market apps | [AGPK-MARKET](https://github.com/AIAGENTNETLLC/AGPK-MARKET) |

A system update should ship runtime + UI sources + (when settings chrome changes) the matching control-center binary under the same version.
