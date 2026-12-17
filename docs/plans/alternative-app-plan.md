# Plan: a cleaner, modern alternative to Snapmaker Luban (macOS 27+)

Status: draft · based on upstream `Snapmaker/Luban` `main` @ `db573f5df` (v4.15.2) · nothing below has been built or run on macOS yet.

## 1. Why the warning appears

macOS shows "App Update Required … An Apple silicon update may be available" for **Intel-only (x86_64) binaries**. macOS 28 drops Rosetta 2, so the installed Luban build will not launch. Two separate problems sit behind that:

1. **Immediate:** the installed copy is Intel-only. Upstream already has an arm64 target (`npm run build:mac-arm64`, `electron-builder.yml`). Installing or building an arm64 release is the stopgap. Whether the bundled engine binaries (`snapmaker-luban-engine`, `@snapmaker/snapmaker-lunar`) are native arm64 must be checked on a Mac.
2. **Structural:** Luban runs on Electron 15 (2021), React 17, webpack 4, antd 4, three 0.124, TypeScript 4.4, ESLint 7. None of these are maintained, and Electron 15 predates support for current macOS releases. A rebuilt arm64 app on this stack may run on macOS 27 but is not a base to keep building on.

## 2. What the codebase is (measured)

| Area | Finding |
| --- | --- |
| Size | ~219k lines: JS 56k, JSX 33k, TS 58k, TSX 31k, Stylus 12.6k, JSON 35k |
| Process model | Electron main (`src/main.js`) starts an embedded Express + socket.io server (`src/server`) and a renderer (`src/app`) that talks to it over sockets |
| UI | ~680 files under `src/app/ui`: 83 page files, 242 widget files, plus SVG editor and modals. State in 49 Redux "flux" files |
| Core logic (server) | slicer (`src/server/slicer`), G-code and toolpath generation (`lib/ToolPathGenerator`, `lib/ToolPath`, `lib/GcodeGenerator`, `lib/MeshProcess`), task manager with workers, machine services |
| Device comms | SACP over serial, TCP and UDP; SSTP over HTTP; text serial (Marlin). `serialport` 10.5 is a native module |
| Machines | A150, A250, A350, Original, Original Extended, 2.0 modules, Artisan, J1, Ray (`src/app/machines`) |
| Workspaces | 3D printing, laser, CNC, Ray laser workspace, device workspace |
| Engines | Slicing and laser/CNC toolpaths are done by external binaries/packages published by Snapmaker |
| Tests | no unit tests under `src/`; ~10 scripts in `test/` |
| Licence | **AGPL-3.0-or-later** |

## 3. Constraints that shape the plan

- **Licence.** Any code carried over keeps AGPL-3.0-or-later and its copyright notices; the alternative must be published under the same licence. A clean-room reimplementation of a feature may choose its own licence, but I recommend AGPL throughout: it removes the ambiguity and lets us reuse the protocol and toolpath code.
- **Branding.** "Snapmaker", "Luban" and the logo are Snapmaker's. The alternative needs its own name and icon, and must not imply it is official.
- **Hardware compatibility is the product.** Printing to real machines requires SACP/SSTP behaviour to be exact. Port protocol code with its tests rather than rewriting it from memory.
- **Project files.** Keep reading `.snap3dp`, `.snapcnc`, `.snaplzr` so existing user projects open.
- **Engine binaries are the biggest risk.** If the slicer/toolpath engines have no arm64 macOS build, we must build them from source (CuraEngine fork) before anything else works.

## 4. Options

| | Approach | Pros | Cons |
| --- | --- | --- | --- |
| A | Upgrade Luban in place (Electron, React, webpack) | Fastest route to macOS 27 | Not "cleaner"; keeps the sockets-to-embedded-server design and 12k lines of Stylus; large merge burden against upstream |
| **B** | **New app, recent Electron + React/TS, reusing proven core (protocol, slicing glue, toolpaths) as a tested library** | Clean UI and architecture, cross-platform, reuses hard-won logic, keeps Node native modules and Snapmaker SDKs | Still a big build; Electron weight |
| C | Native SwiftUI/Metal | Best Mac feel | macOS only, drops Windows/Linux users, rewrites the 3D and SVG editors from zero, cannot use the JS SDKs |
| D | Tauri | Smaller bundle | Core relies on Node packages (serialport, SACP SDK, lunar); would need a sidecar Node anyway |

**Recommendation: B.** Phase 0 (arm64 stopgap) happens in parallel so you are not blocked.

## 5. Target architecture (option B)

```
apps/desktop      Electron main + preload (contextIsolation on, no embedded HTTP server)
packages/ui       "Signal" components + tokens (React, CSS variables)
packages/core     slicing, toolpaths, G-code, project files   (pure TS, no Electron)
packages/devices  SACP/SSTP/serial channels, discovery        (Node)
packages/machines machine + material + profile definitions    (JSON/TS, typed)
```

- **Process boundary:** typed IPC (`contextBridge`) replaces Express + socket.io. Long jobs (slice, toolpath) run in utility processes/workers with progress events.
- **Stack:** Electron (current stable), Vite, React 19, strict TypeScript, pnpm workspaces, Zustand or Redux Toolkit per feature, react-three-fiber on current three.js, Vitest + Playwright, ESLint 9 + Prettier.
- **Styling:** CSS variables generated from Signal `tokens.json`; headless primitives (Radix) styled by Signal. No Stylus, no antd.
- **Build/release:** universal or per-arch arm64+x64 macOS, hardened runtime, notarisation, CI on macOS runners, tested on macOS 26 and the 27 beta. Drop Google Analytics (`gaEvent.ts`); telemetry opt-in or none.
- **i18n:** keep i18next and import upstream translation JSON; English first, German second.

## 6. Applying the Signal design system

Signal was written for DIVERA, so some of it transfers directly and some needs a deliberate adaptation.

**Reuse as is:** ink-on-white / white-on-ink monochrome, Geist + Geist Mono, 1px hairline borders, radii (6/8/12), 4px spacing scale, 40px default control, `focus` ring, light and dark as equals, 150ms colour-only motion, 4.5:1 contrast rule.

**Re-map semantics** (Signal says red = live alarm only):

| Signal token | In this app |
| --- | --- |
| `alarm` | errors, emergency stop, destructive actions, job failed. Still nothing decorative |
| `success` (teal) | connected, job finished, heating target reached |
| `warning` | heating, filament runout, needs attention |
| `info` | neutral notices, tips |
| `primary` (ink) | main action: Slice, Send, Start |

**Gaps to design** (Signal has 12 components, none for a CAD/CAM tool): 3D viewport chrome and view cube, canvas toolbar, parameter panel with number+slider inputs and units, collapsible settings groups with "modified" markers, object list/tree, G-code layer scrubber, console, progress/job card, machine picker, dialogs and toasts, tooltips, tables, menus and shortcuts. I would add these as a Signal extension (tokens unchanged), starting dark since 3D viewports are used dark more often.

**Language:** Signal's copy rules (sentence case, verbs on buttons, errors say what happened and what to do, no exclamation marks) apply. The DIVERA vocabulary (Alarm, Rückmeldung) does not.

**Open question:** the Signal artifact's own wording is DIVERA-specific; confirm you want it extended in place or forked as a second system.

## 7. Phases

Estimates assume 1–2 experienced developers and are rough.

| # | Phase | Output | Est. |
| --- | --- | --- | --- |
| 0 | **Stopgap** | arm64 build of upstream running on your Mac; list of any non-arm64 binaries | days |
| 1 | **Spike and de-risk** | engine binaries run natively on arm64 macOS (or build-from-source recipe); one machine connects over SACP from the new shell; Electron + Vite skeleton signed and notarised in CI | 2–3 wks |
| 2 | **Foundations** | monorepo, tooling, Signal tokens + base components, app shell, settings, i18n | 2–3 wks |
| 3 | **Core extraction** | `core`, `devices`, `machines` ported with tests and upstream fixtures (`test/fixtures`, `cura-config`) | 4–6 wks |
| 4 | **Workspace + connection** | discovery, connect, file transfer, console, job status, camera | 3–4 wks |
| 5 | **3D printing slice** | viewport, import, transform/arrange, profiles/materials, slice, G-code preview, send | 8–10 wks |
| 6 | **Laser and CNC** | SVG/canvas editor, text, image processing, toolpath generation, simulation | 10–14 wks |
| 7 | **Ray, remaining machines, project migration** | Ray workspace, A350/Artisan/J1 specifics, old project import | 4–6 wks |
| 8 | **Beta** | a11y pass, performance, crash reporting (opt-in), docs, macOS 27 beta soak | 4 wks |

Rough total for feature parity: **9–14 months**. A usable "3D printing only" release lands after phase 5 (~5 months) and is the sensible first public milestone.

## 8. Risks

1. Engine binaries lack arm64 / macOS 27 builds → build CuraEngine fork from source (phase 1 decides this).
2. Undocumented device behaviour → port SACP/SSTP with upstream tests; keep a hardware test matrix (at least one printer, one laser/CNC module).
3. Feature creep: 242 widgets is mostly parameter panels. Rebuild from a data-driven settings schema rather than one component per setting.
4. Upstream moves: pin a base commit and diff periodically for profile and protocol fixes.
5. macOS 27 is not yet verified; only a Mac can settle that.

## 9. Decisions needed from you

1. Option B as recommended, or A (faster, less clean)?
2. Product name (cannot use Snapmaker/Luban).
3. Platforms: macOS only first, or Windows/Linux too?
4. Scope of v1: 3D printing first, or all three workspaces?
5. Extend Signal in place or fork it?
6. Which machines and Snapmaker models do you actually own (decides the test matrix)?
