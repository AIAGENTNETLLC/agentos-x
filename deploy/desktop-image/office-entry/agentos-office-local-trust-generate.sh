#!/bin/bash
# agentos-office-local-trust-generate.sh — root oneshot: mint per-machine Office local trust
# - NOT baked into ISO content (file created at first boot on the machine)
# - root:root 0400 under /etc/agentx — User=agentx SSH cannot read
# - systemd EnvironmentFile injects into agentx-daemon / office-suite-api only
set -euo pipefail

TOKEN_PATH="${OFFICE_LOCAL_TRUST_PATH:-/etc/agentx/office_local_trust.token}"
ENV_PATH="${OFFICE_LOCAL_TRUST_ENV_PATH:-/etc/agentx/office_local_trust.env}"

if [ "$(id -u)" -ne 0 ]; then
  echo "ERR: must run as root" >&2
  exit 1
fi

mkdir -p /etc/agentx
chmod 755 /etc/agentx

if [ -f "$TOKEN_PATH" ] && [ -s "$TOKEN_PATH" ]; then
  # ensure perms / env file present
  chmod 400 "$TOKEN_PATH" || true
  chown root:root "$TOKEN_PATH" || true
  if [ ! -f "$ENV_PATH" ]; then
    tok=$(tr -d ' \n\r\t' <"$TOKEN_PATH")
    printf 'OFFICE_LOCAL_TRUST_TOKEN=%s\n' "$tok" >"$ENV_PATH"
    chmod 400 "$ENV_PATH"
    chown root:root "$ENV_PATH"
  fi
  echo "OK office local trust already present"
  exit 0
fi

# Prefer office-suite-api binary path if we ever add a subcommand; for now urandom hex
tok=$(od -An -tx1 -N32 /dev/urandom | tr -d ' \n')
if [ ${#tok} -lt 32 ]; then
  echo "ERR: failed to generate token" >&2
  exit 1
fi

printf '%s\n' "$tok" >"$TOKEN_PATH"
chmod 400 "$TOKEN_PATH"
chown root:root "$TOKEN_PATH"

printf 'OFFICE_LOCAL_TRUST_TOKEN=%s\n' "$tok" >"$ENV_PATH"
chmod 400 "$ENV_PATH"
chown root:root "$ENV_PATH"

# Best-effort: agentx user must not be able to open the file
if id agentx >/dev/null 2>&1; then
  if runuser -u agentx -- test -r "$TOKEN_PATH" 2>/dev/null \
    || su -s /bin/sh agentx -c "test -r '$TOKEN_PATH'" 2>/dev/null; then
    echo "ERR: token still readable by agentx — abort" >&2
    exit 1
  fi
fi

echo "OK office local trust generated (root-only; systemd EnvironmentFile for units)"
