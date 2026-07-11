#!/usr/bin/env python3
"""AHCP surface conformance harness (终态工程门禁).

Validates:
1. JSON Schema (ahcp.surface.schema.json)
2. feature→command referential integrity
3. badge=full ⇒ uncovered empty + every command runtime=shipped
4. parity coverage: every feature_id appears in ≥1 parity task
5. optional: host catalog file lists every command id

Exit 0 = conformant; non-zero = fail with machine-readable report on stdout.
"""

from __future__ import annotations

import argparse
import json
import sys
from datetime import datetime, timezone
from pathlib import Path


def load(p: Path):
    return json.loads(p.read_text(encoding="utf-8"))


def validate_schema(instance: dict, schema: dict) -> list[str]:
    """Minimal required-field + enum checks (no external jsonschema dep required).
    If jsonschema is installed, use it for full draft-2020-12 validation.
    """
    errors: list[str] = []
    try:
        import jsonschema  # type: ignore

        jsonschema.Draft202012Validator(schema).validate(instance)
        return []
    except ImportError:
        pass
    except Exception as e:  # noqa: BLE001
        return [f"jsonschema: {e}"]

    # Fallback subset
    for key in schema.get("required", []):
        if key not in instance:
            errors.append(f"missing required top-level field: {key}")
    badge = instance.get("badge")
    if badge not in ("full", "partial", "experimental"):
        errors.append(f"invalid badge: {badge}")
    if badge == "full" and instance.get("uncovered_features"):
        errors.append("badge=full but uncovered_features is non-empty")
    for i, f in enumerate(instance.get("features") or []):
        for k in (
            "feature_id",
            "title",
            "description",
            "human_path",
            "commands",
            "side_effects",
            "sensitivity",
        ):
            if k not in f:
                errors.append(f"features[{i}] missing {k}")
    for i, c in enumerate(instance.get("commands") or []):
        for k in (
            "id",
            "implementation",
            "transport",
            "runtime",
            "input_schema",
            "output_schema",
            "errors",
        ):
            if k not in c:
                errors.append(f"commands[{i}] missing {k}")
    return errors


def main(argv: list[str] | None = None) -> int:
    ap = argparse.ArgumentParser(description="Validate AHCP surface package")
    ap.add_argument("--surface", type=Path, required=True)
    ap.add_argument("--schema", type=Path, required=True)
    ap.add_argument(
        "--host-catalog",
        type=Path,
        help="Optional JSON array of command ids the host dispatches",
    )
    ap.add_argument(
        "--require-full-parity-coverage",
        action="store_true",
        help="Fail if any feature lacks a parity task (required for badge=full)",
    )
    ap.add_argument("--write-report", type=Path, help="Write JSON report path")
    args = ap.parse_args(argv)

    surface = load(args.surface)
    schema = load(args.schema)
    errors = validate_schema(surface, schema)

    cmd_ids = {c["id"] for c in surface.get("commands") or []}
    feature_ids = {f["feature_id"] for f in surface.get("features") or []}

    for f in surface.get("features") or []:
        for cid in f.get("commands") or []:
            if cid not in cmd_ids:
                errors.append(
                    f"feature {f.get('feature_id')} references missing command {cid}"
                )

    for t in surface.get("parity_tasks") or []:
        for fid in t.get("feature_ids") or []:
            if fid not in feature_ids:
                errors.append(f"parity task {t.get('id')} unknown feature {fid}")
        for step in t.get("agent_commands") or []:
            cid = step.get("id")
            if cid not in cmd_ids:
                errors.append(f"parity task {t.get('id')} unknown command {cid}")

    covered: set[str] = set()
    for t in surface.get("parity_tasks") or []:
        covered.update(t.get("feature_ids") or [])
    coverage = (len(covered) / len(feature_ids)) if feature_ids else 0.0
    missing_parity = sorted(feature_ids - covered)

    if surface.get("badge") == "full" or args.require_full_parity_coverage:
        for fid in missing_parity:
            errors.append(f"feature lacks parity task: {fid}")

    if surface.get("badge") == "full":
        for c in surface.get("commands") or []:
            if c.get("runtime") != "shipped":
                errors.append(f"full badge requires runtime=shipped: {c.get('id')}")

    dispatch_aligned = True
    if args.host_catalog and args.host_catalog.is_file():
        catalog = load(args.host_catalog)
        if isinstance(catalog, dict):
            host_ids = set(catalog.get("command_ids") or catalog.get("tools") or [])
        else:
            host_ids = set(catalog)
        missing = sorted(cmd_ids - host_ids)
        if missing:
            dispatch_aligned = False
            for m in missing:
                errors.append(f"host catalog missing command: {m}")

    conf = surface.get("conformance") or {}
    # recompute expected conformance block
    expected_status = {
        "full": "conformant_full",
        "partial": "conformant_partial",
        "experimental": "experimental",
    }.get(surface.get("badge"), "nonconformant")
    if errors:
        expected_status = "nonconformant"

    report = {
        "ok": not errors,
        "checked_at": datetime.now(timezone.utc).isoformat(),
        "surface": str(args.surface),
        "badge": surface.get("badge"),
        "feature_count": len(feature_ids),
        "command_count": len(cmd_ids),
        "parity_task_count": len(surface.get("parity_tasks") or []),
        "parity_feature_coverage": round(coverage, 4),
        "missing_parity_features": missing_parity,
        "dispatch_aligned": dispatch_aligned,
        "schema_validated": not any(e.startswith("jsonschema") or e.startswith("missing required") for e in errors) and not errors,
        "conformance_status": expected_status,
        "declared_conformance": conf,
        "errors": errors,
    }

    if args.write_report:
        args.write_report.parent.mkdir(parents=True, exist_ok=True)
        args.write_report.write_text(
            json.dumps(report, ensure_ascii=False, indent=2) + "\n", encoding="utf-8"
        )

    print(json.dumps(report, ensure_ascii=False, indent=2))
    return 0 if report["ok"] else 2


if __name__ == "__main__":
    sys.exit(main())
