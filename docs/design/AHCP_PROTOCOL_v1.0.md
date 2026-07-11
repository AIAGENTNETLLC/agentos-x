# AHCP Protocol Specification — Version 1.0

| Field | Value |
|---|---|
| **Name** | AHCP (Agent-Human Capability Parity) |
| **Protocol version** | **1.0.0** |
| **Status** | **Normative · end-state engineering package** |
| **Date** | 2026-07-11 |
| **Machine readable** | See §14 document index |
| **Reference sample** | Full-product Chromium/Chrome (`org.chromium.Chromium`) |
| **Sample surface** | `/ahcp/v1/samples/browser.surface.json` |
| **Schema** | `/ahcp/v1/schema/ahcp.surface.schema.json` |
| **Errors** | `/ahcp/v1/errors.json` |
| **Transports** | `/ahcp/v1/bindings/transports.json` |
| **Harness** | `docs/design/ahcp/conformance/validate_surface.py` |
| **Design authority (repo)** | `agentos-x/docs/design/AHCP.md` + this file + schema/ |

This document is the **formal protocol edition** of AHCP for ecosystem publication.  
It supersedes draft **0.1.0** for public conformance claims. Editorial history remains in `AHCP.md`.

---

## 1. Abstract

AHCP defines how software is adapted so that **agents achieve the same capability depth as humans**, with a single interface difference:

- **Humans** use keyboard, mouse, and other human input devices.
- **Agents** use a structured **command surface**.

The standard is intentionally open: any vendor may publish an adaptation package; AgentNet does not need to implement every application.

---

## 2. Normative language

The key words **MUST**, **MUST NOT**, **SHOULD**, **MAY** are to be interpreted as described in RFC 2119.

---

## 3. Axiom (normative)

1. **Capability parity.** For a conformant adaptation package, every human-reachable feature of the declared software MUST be agent-reachable.
2. **Interface substitution.** Humans use human I/O; agents use commands. Capability boundaries MUST NOT shrink because the actor is an agent.
3. **Evidence over assertion.** Conformance is demonstrated by **Parity Tasks**, not by marketing claims or partial demos.
4. **Open implementation.** Transports (CLI, HTTP, MCP, plugins, local RPC) are interchangeable if the command shape and parity hold.

---

## 4. Software object and scope

### 4.1 Declaring the software

An adaptation package MUST name a **software object** (`software.name` + version).  
The package MUST declare **all human-reachable features of that software object**.

### 4.2 Choosing the object carefully

Vendors MAY define a **narrow software object** (example: “headless browser command surface”) rather than an entire consumer desktop browser product.

Rules:

- The object’s feature list MUST be complete for **that** object.
- The package MUST NOT imply coverage of a larger product (e.g. full Chrome UI) if the object is narrower.
- Claiming **AHCP Full** for object *S* means full parity on *S*, not on every related product.

**Reference sample:** `agentos-x.browser` is Full for the AgentOS X headless browser command surface only—not for desktop Chromium as a consumer browser.

### 4.3 Partial packages

If any human-reachable feature of the declared object is missing from the command surface:

- `badge` MUST be `partial` (not `full`);
- missing features MUST appear in `uncovered_features[]`;
- public materials MUST NOT claim AHCP Full.

---

## 5. Conformance badges

| Badge | Meaning |
|---|---|
| `full` | All features declared; none uncovered; parity tasks cover declared features |
| `partial` | Honest subset; uncovered listed |
| `experimental` | Unstable implementation (often high `ui-drive` ratio); must disclose fragility |

Public phrase **“AHCP conformant”** without qualifier means **`full`**.

---

## 6. Command surface requirements

### 6.1 Command

Each command MUST include:

| Field | Requirement |
|---|---|
| `id` | Stable string identifier |
| `implementation` | One of: `native`, `cli`, `http`, `mcp`, `plugin`, `ui-drive`, `other` |
| `input_schema` | JSON Schema (or equivalent machine schema) |
| `output_schema` | JSON Schema (or equivalent) |
| error semantics | Documented failure modes |

### 6.2 Feature mapping

Each feature MUST map to one or more commands (`commands[]`) such that the human outcome is achievable.

### 6.3 UI-drive (default policy)

| Rule | Requirement |
|---|---|
| Preferred | Stable native/CLI/HTTP/plugin surfaces |
| Allowed | `implementation=ui-drive` as a transitional path |
| Mandatory | Every ui-drive command MUST be labeled |
| Forbidden | Labeling ui-drive as `native` |
| Parity | ui-drive MUST still pass the same Parity Tasks |

### 6.4 Observability and control

For non-instant operations, packages SHOULD expose status/progress and cancel.  
Write operations MUST return a result handle (path, URI, resource id, or equivalent).  
High-sensitivity commands MUST declare `sensitivity` of `approval` when they exceed ordinary operator write risk (arbitrary code execution, irreversible external side effects, etc.).

### 6.5 Security

- Caller identity (human vs agent principal) MUST be auditable by the host.
- Agent privilege MUST NOT exceed human privilege for the same software object.
- Side effects MUST be declared per feature.

---

## 7. Adaptation package document (`ahcp.surface`)

### 7.1 Media type and path convention

| Item | Value |
|---|---|
| Preferred filename | `ahcp.surface.json` |
| `ahcp_version` | Protocol version string, e.g. `"1.0.0"` |
| Published sample path | `/ahcp/v1/samples/<name>.surface.json` |

### 7.2 Required top-level fields

```
ahcp_version, badge, software, vendor, features, uncovered_features, commands, parity_tasks
```

Field semantics match the reference sample and `AHCP.md` §5.

### 7.3 Parity Tasks

Each task MUST include:

- `id`
- `feature_ids[]`
- `human_steps[]`
- `agent_commands[]` (ordered command invocations with args)
- `expect` (machine-checkable outcome predicates)

Hosts and listing directories MAY sample tasks for audit; absence of tasks is non-conformant.

---

## 8. Reference sample (normative illustration)

| Item | Value |
|---|---|
| Software | **`org.chromium.Chromium`** — desktop Chromium / Google Chrome (**full product**) |
| Badge | **`full`** |
| Feature inventory | 78 human features: navigation, tabs/windows, bookmarks, history, downloads, extensions, settings, passwords/autofill, privacy, DevTools, PDF, media, cast, task manager, … |
| Implementation | AgentOS X `chrome_tools` — CDP for page/session ops; `$AGENTX_HOME/chrome/` profile store for bookmarks/history/downloads/extensions/settings/passwords/autofill/profiles |
| Uncovered | **0** |
| Surface URL | `/ahcp/v1/samples/browser.surface.json` |

### 8.1 What this sample is for

Chrome is the **canonical full-application adaptation target**: if AHCP can express and ship Chrome command parity, it can express GIMP, editors, and IDE-class software.

### 8.2 Anti-gaming rule (retained)

The sample **MUST** target the full desktop browser product. Redefining Chrome as a 8-tool headless subset to claim Full is non-conformant.

---

## 9. Host / marketplace responsibilities

A host that claims to consume AHCP packages SHOULD:

1. Load `ahcp.surface` and register commands into its capability directory.
2. Enforce declared sensitivity / approval gates.
3. Audit command invocations.
4. Reject Full claims when `uncovered_features` is non-empty.

AgentNet public developer docs publish the protocol and the browser sample for ecosystem alignment.

---

## 10. Versioning

| Change type | Version impact |
|---|---|
| Clarifications, samples, non-breaking field additions | `1.0.x` patch/minor as announced |
| Breaking schema or axiom changes | New major (`2.0.0`) with migration note |

Packages MUST set `ahcp_version` to the protocol version they claim.

---

## 11. Non-goals

AHCP does not specify GUI visual design, billing, multi-agent scheduling, or force a single transport (MCP-only is not required).

---

## 12. Conformance harness (normative for Full)

Hosts and package authors MUST run the public harness for Full claims:

```bash
python3 docs/design/ahcp/conformance/validate_surface.py \
  --surface path/to/ahcp.surface.json \
  --schema docs/design/ahcp/schema/ahcp.surface.schema.json \
  --host-catalog path/to/host_catalog.json \
  --require-full-parity-coverage \
  --write-report path/to/report.json
```

Full badge requires harness `ok: true` with:

- `parity_feature_coverage == 1.0`
- `dispatch_aligned == true`
- empty `errors`

Reference Chrome sample report: `/ahcp/v1/conformance/last-report.json`.

---

## 13. Error model and transports

- **Errors:** every command failure SHOULD map to `ahcp.*` codes in `/ahcp/v1/errors.json` and the result envelope defined there.
- **Transports:** builtin tool_calls, MCP `tools/call`, HTTP `POST /ahcp/v1/commands/{id}`, CLI — see `/ahcp/v1/bindings/transports.json` with worked examples.

---

## 14. Document index (publication)

| Artifact | Path |
|---|---|
| Human protocol | this file / docs `#ahcp` |
| Protocol bundle | `/ahcp/v1/protocol.json` |
| Surface JSON Schema | `/ahcp/v1/schema/ahcp.surface.schema.json` |
| Error catalog | `/ahcp/v1/errors.json` |
| Transport bindings | `/ahcp/v1/bindings/transports.json` |
| Chrome sample | `/ahcp/v1/samples/browser.surface.json` |
| Conformance report | `/ahcp/v1/conformance/last-report.json` |
| Agent-web paradigm | `/agent-web/v1/paradigm.json` |
| Agent-web entrance wire | `/agent-web/v1/entrance.json` |

Repo authority: `agentos-x/docs/design/ahcp/**`.

---

## 15. Change log

| Version | Date | Notes |
|---|---|---|
| 0.1.0 | 2026-07-11 | Internal draft axiom and S0–S4 |
| 1.0.0 | 2026-07-11 | Formal protocol + Chrome sample |
| **1.0.0-endstate** | **2026-07-11** | JSON Schema, error catalog, transports, full parity coverage (78/78), harness, entrance wire; no transitional badges in reference sample |
