#!/bin/sh
set -e
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
fail=0
# UI
sh "$ROOT/scripts/validate-ui-components.sh" || fail=1
# lang
for d in "$ROOT"/lang/*/ ; do
  [ -d "$d" ] || continue
  id=$(basename "$d")
  [ -f "$d/AGPK_MANIFEST.json" ] || { echo "FAIL lang $id manifest"; fail=1; continue; }
  [ -f "$d/install.sh" ] || { echo "FAIL lang $id install"; fail=1; }
  python3 -c "import json; m=json.load(open('$d/AGPK_MANIFEST.json')); assert m.get('package_id'); assert m.get('version')" || fail=1
  echo "OK lang $id"
done
exit $fail
