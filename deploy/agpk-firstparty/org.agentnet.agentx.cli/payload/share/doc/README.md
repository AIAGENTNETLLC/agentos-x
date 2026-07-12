# AgentX CLI (AGPK)

Installs a wrapper under `$AGPK_INSTALL_ROOT/bin/agentx` that execs:

1. `$AGPK_AGENTX_BIN` if set
2. else `agentx` from PATH
3. else `/opt/agentx/bin/agentx` if present

Uninstall removes the install root only (does not delete system-wide agentx).
