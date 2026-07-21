#!/bin/sh
# Apply a simple gsettings.ini (sections = schemas, key=value lines).
# Usage: apply-gsettings-ini.sh /path/to/gsettings.ini
# Skips unknown keys/schemas; safe on headless (gsettings missing → exit 0 with note).
set -eu
INI="${1:-}"
if [ -z "$INI" ] || [ ! -f "$INI" ]; then
  echo "usage: $0 gsettings.ini" >&2
  exit 2
fi
if ! command -v gsettings >/dev/null 2>&1; then
  echo "NOTE: gsettings not available — skip $INI"
  exit 0
fi
schema=""
while IFS= read -r line || [ -n "$line" ]; do
  case "$line" in
    ""|\#*) continue ;;
    \[*\])
      schema=$(printf '%s' "$line" | sed 's/^\[//;s/\]$//')
      continue
      ;;
  esac
  key=$(printf '%s' "$line" | cut -d= -f1 | sed 's/[[:space:]]*$//')
  val=$(printf '%s' "$line" | cut -d= -f2- | sed 's/^[[:space:]]*//;s/[[:space:]]*#.*$//')
  case "$key" in ""|\#*) continue ;; esac
  [ -n "$schema" ] || continue
  if gsettings set "$schema" "$key" "$val" 2>/dev/null; then
    echo "OK $schema $key"
  else
    echo "SKIP $schema $key"
  fi
done < "$INI"
