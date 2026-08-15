# FULL agentx OTA CLI — sole build source

The `bin/agentx` that goes into an update or ISO must be the **full** CLI (`upgrade --package` + `--ota-manifest`).

| Role | Path |
|------|------|
| Full CLI source | this repository (`cargo build --release -p agentx-cli`) |
| Historical monorepo tree | not the bake/update source |

发版前 GATE：`agentx upgrade --help | grep package` 且 `stat -c%s` > 30000000。
