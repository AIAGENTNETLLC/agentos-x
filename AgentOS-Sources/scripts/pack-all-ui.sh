#!/bin/sh
set -e
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
"$ROOT/scripts/validate-ui-components.sh"
for d in "$ROOT"/components/ui/*/ ; do
  id=$(basename "$d")
  [ -f "$d/AGPK_MANIFEST.json" ] || continue
  "$ROOT/scripts/pack-ui-component.sh" "$id"
done
ls -la "$ROOT/dist" 2>/dev/null | tail -30
