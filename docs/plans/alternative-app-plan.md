# Plan: a fast, native alternative to Snapmaker Luban (Rust, macOS 27+)

Status: draft v3 (Rust-first, **re-scoped to laser + CNC: see section 13, which supersedes the phase order in section 7**) · based on upstream `Snapmaker/Luban` `main` @ `db573f5df` (v4.15.2) · nothing below has been built or run on macOS yet. Estimates are rough and assume 1–2 experienced developers.

## 1. Why the macOS warning appears

macOS shows "App Update Required … An Apple silicon update may be available" for **Intel-only (x86_64) binaries**. macOS 28 drops Rosetta 2, so the installed Luban will stop launching. (Inferred from the dialog; the installed app has not been inspected.)

- **Stopgap:** upstream already has an arm64 target (`npm run build:mac-arm64`). Whether its bundled engines (`snapmaker-luban-engine`, `@snapmaker/snapmaker-lunar`) are native arm64 must be checked on a Mac.
- **Structural:** Luban runs on Electron 15 (2021), React 17, webpack 4, antd 4, three 0.124, TypeScript 4.4. Unmaintained, heavy, and the main source of the performance complaints (viewport, G-code preview, geometry in JS).

## 2. What the codebase is (measured)

| Area | Finding |
| --- | --- |
| Size | ~219k lines: JS 56k, JSX 33k, TS 58k, TSX 31k, Stylus 12.6k, JSON 35k |
| Process model | Electron main (`src/main.js`) starts an embedded Express + socket.io server (`src/server`); renderer (`src/app`) talks to it over sockets |
| UI | ~680 files in `src/app/ui`: 83 page files, 242 widget files, SVG editor, modals; 49 Redux "flux" files |
| Core logic | slicer glue (`src/server/slicer`), G-code/toolpath/mesh code (`lib/ToolPathGenerator`, `ToolPath`, `GcodeGenerator`, `MeshProcess`), task manager, machine services |
| Device comms | SACP over serial/TCP/UDP, SSTP over HTTP, text serial (Marlin); Snapmaker's JS SDK `@snapmaker/snapmaker-sacp-sdk` |
| Machines | A150, A250, A350, Original, Original Extended, 2.0 modules, Artisan, J1, Ray (`src/app/machines`) |
| Workspaces | 3D printing, laser, CNC, Ray laser workspace, device workspace |
| Engines | external packages/binaries from Snapmaker (CuraEngine-based printing engine, "lunar" laser/CNC toolpath engine) |
| Tests | none under `src/`; ~10 scripts and fixtures in `test/` |
| Licence | **AGPL-3.0-or-later** |

## 3. Constraints

- **Licence:** carried-over code (profiles, protocol logic ported from the SDK/Luban) keeps AGPL-3.0-or-later and notices. Publish the whole app under AGPL-3.0-or-later; it removes ambiguity.
- **Branding:** "Snapmaker", "Luban" and the logo are Snapmaker's. New name and icon; don't imply it is official.
- **Hardware compatibility is the product:** SACP/SSTP must behave exactly. Port against upstream behaviour and test on real machines.
- **Project files:** keep reading `.snap3dp`, `.snapcnc`, `.snaplzr`.
- **Engines are the biggest risk:** Rust has no mature slicer. The printing engine stays a **sidecar binary** (CuraEngine fork, AGPL) built natively for arm64; the laser/CNC "lunar" engine is closed to us until checked, so toolpath generation may need a Rust reimplementation.

## 4. Decision: Rust-first, with a toolkit spike

Options considered:

| | Approach | Verdict |
| --- | --- | --- |
| A | Upgrade Luban in place | Fastest to macOS 27, not cleaner or faster. Only as stopgap |
| B | New Electron + React/TS app | Cleaner, still Electron |
| **C** | **Rust core + native UI, `wgpu` viewport, engines as sidecars** | **Chosen: best performance and size, native arm64 on macOS** |
| D | Rust core + Tauri (webview UI) | **Fallback** if the spike shows the laser/CNC editor is too costly natively |
| E | SwiftUI/Metal | Mac only, loses Windows/Linux |

Candidate UI toolkits for C:

| Toolkit | For | Against |
| --- | --- | --- |
| Slint | declarative, real theming (Signal tokens map well), AGPL-compatible licence option | smaller ecosystem; custom canvas needs work |
| egui | fastest to build, great for tool UIs, AccessKit support | harder to polish to Signal's look; immediate mode |
| iced | clean architecture | fewer ready widgets |
| Tauri | reuses Signal CSS/React as is | UI stays a webview (fallback D) |

## 5. Target architecture

```
crates/
  luban-core       mesh ops, arrange, transforms, project files, G-code parse/gen (pure Rust, no UI)
  luban-toolpath   laser/CNC toolpaths (SVG -> paths -> G-code), vector + raster
  luban-devices    SACP / SSTP / serial / discovery (tokio, serialport)
  luban-machines   machines, materials, print profiles as typed data (+ import of upstream JSON)
  luban-engine     sidecar runner for the slicing engine, progress parsing
  luban-render     wgpu viewport: meshes, G-code layers (instanced/streamed), picking, gizmos
  luban-ui         Signal theme + components for the chosen toolkit
apps/desktop       the application
engines/           build recipes for the CuraEngine sidecar (arm64 + x64)
```

- No embedded HTTP server and no socket layer: UI calls core directly; long jobs run on worker threads with progress channels.
- Likely crates (to confirm in the spike): `wgpu`, `winit`, `tokio`, `serialport`, `nalgebra`/`glam`, `usvg`/`resvg`, `lyon`, `clipper2`-style polygon ops, `stl_io`, a 3MF reader, `serde`, `fluent` for i18n (import upstream translation JSON).
- Build/release: cargo workspace, arm64 + x64 macOS, hardened runtime and notarisation, CI on macOS runners, tested on macOS 26 and the 27 beta. No analytics by default.

## 6. Applying the Signal design system

Signal (Divera) is web-based: CSS variables + React components. In a native toolkit the **tokens carry over, the components are rebuilt**.

- **Tokens:** generate a Rust `theme.rs` (or the toolkit's theme file) from Signal `tokens.json` so there is a single source of truth: colours (light/dark), Geist/Geist Mono, radii 6/8/12, 4px spacing, control heights 32/40/48, 1px hairlines, 2px focus ring, 150ms colour-only transitions, 4.5:1 contrast.
- **Semantics re-mapped** (Signal reserves red for live alarms): `alarm` = errors, emergency stop, destructive actions, failed job; `success` = connected, finished, target temperature reached; `warning` = heating, filament runout, needs attention; `info` = neutral notes; `primary` ink = Slice / Send / Start.
- **Components to design** (Signal has 12; none for a CAD/CAM tool): viewport chrome and view cube, canvas toolbar, parameter panel (number + slider + unit), settings groups with "modified" markers, object list, G-code layer scrubber, console, job/progress card, machine picker, dialogs, toasts, menus, tooltips, tables.
- **Dark first** for the viewport; light and dark both supported.
- **Copy:** sentence case, verbs on buttons, errors say what happened and what to do, no exclamation marks. DIVERA vocabulary does not apply. English first, German second.
- **Accessibility:** native toolkits vary; the spike scores this (AccessKit, keyboard focus, screen-reader labels).
- Open: extend Signal in place or fork it as a second system.

## 7. Phases

| # | Phase | Output | Est. |
| --- | --- | --- | --- |
| 0 | **Stopgap** | arm64 build of upstream running on your Mac; list of non-arm64 binaries | days |
| 1 | **Toolkit spike (go/no-go)** | See section 8 | 2–3 wks |
| 2 | **Engine and device de-risk** | arm64 CuraEngine sidecar builds and slices a test model; lunar engine status known; one machine connects over SACP from Rust | 3–4 wks |
| 3 | **Foundations** | workspace, CI, signing/notarisation, theme from tokens, app shell, settings, i18n | 3 wks |
| 4 | **Core ports with tests** | `luban-machines` (import upstream profiles), `luban-devices`, project file read/write, G-code parser; fixtures from `test/` | 6–8 wks |
| 5 | **Workspace + connection** | discovery, connect, file transfer, console, job status, camera | 4 wks |
| 6 | **3D printing slice (first public milestone)** | viewport, import, transform/arrange, profiles/materials, slice via sidecar, G-code preview, send | 10–12 wks |
| 7 | **Laser and CNC** | canvas/SVG editor, text, image processing, toolpaths, simulation | 14–18 wks |
| 8 | **Ray, remaining machines, project migration** | Ray workspace, A350/Artisan/J1 specifics, old-project import | 6–8 wks |
| 9 | **Beta** | a11y, performance, packaging, docs, macOS 27 beta soak | 4–6 wks |

Rough total for parity: **12–20 months**; a 3D-printing-only release after phase 6 at **6–8 months**. Phase 1's outcome can move these numbers.

## 8. Phase 1: the toolkit spike

Build the **same three screens** in each candidate (Slint, egui, optionally iced; plus a Tauri variant as fallback D), time-boxed to about one week each:

1. **Viewport:** load a 500k-triangle STL, orbit/pan/zoom, select, transform gizmo.
2. **G-code preview:** stream a 200 MB G-code file into layers with a working layer scrubber.
3. **Parameter panel + connection card:** 40 settings with number/slider inputs, groups, "modified" markers, light/dark theme from Signal tokens, keyboard focus order.
4. **Stretch (decides C vs D):** a minimal canvas that imports an SVG, selects/moves/scales shapes and edits a text object.

Score each 1–5, weighted:

| Criterion | Weight |
| --- | --- |
| Viewport frame rate and memory (vs Luban on the same files) | 25% |
| Canvas/editor feasibility (item 4) | 20% |
| Fidelity to Signal and effort to theme | 15% |
| Accessibility and keyboard support | 15% |
| macOS integration (menus, file dialogs, drag and drop, dark mode, notarisation) | 10% |
| Dev velocity and ecosystem maturity | 10% |
| Licence fit (AGPL) | 5% |

**Go/no-go:** if the best native toolkit scores clearly above Tauri overall and item 4 is workable, proceed with C. If item 4 fails badly, switch to D (Rust core + Tauri) and reuse Signal's web components. Record the decision in `docs/plans/`.

## 9. Risks

1. Engines: no arm64 build of the printing/laser engines → build CuraEngine from source; laser/CNC toolpaths may need a Rust reimplementation (largest single unknown, resolved in phase 2).
2. Native UI editor work (laser/CNC canvas) is expensive; fallback D exists.
3. Device behaviour is under-documented; keep a hardware test matrix (a printer and a laser/CNC module at least).
4. Smaller Rust-GUI contributor pool; keep core crates UI-independent so the front-end can change.
5. Scope: 242 upstream widgets are mostly parameter panels; generate them from a typed settings schema instead of hand-building each.
6. Upstream moves on; pin a base commit and review upstream changes for profiles/protocol fixes periodically.
7. macOS 27 compatibility is unverified until tested on a Mac.

## 10. Decisions needed

1. Approve Rust-first with the phase 1 spike as the go/no-go.
2. Product name (cannot be Snapmaker/Luban).
3. Platforms: macOS only first, or Windows/Linux too?
4. First milestone: 3D printing only, or all three workspaces?
5. Extend Signal in place or fork it?
6. Which Snapmaker machines and modules do you own (defines the test matrix)?

## 11. Phase 0 results (checked 2026-12-17, from Linux; no Mac available)

Method: downloaded the pinned engine packages from npm and read the Mach-O headers (nothing was executed).

| Component | Version | macOS binary |
| --- | --- | --- |
| `snapmaker-luban-engine` (`LubanEngine`, printing) | 0.9.1 (latest on npm) | **x86_64 only** |
| `@snapmaker/snapmaker-lunar` (`LunarSlicer`, `LunarTPP`, `LunarMP`, laser/CNC) | 1.4.9 (latest on npm) | **x86_64 only** (all three) |
| `@serialport/bindings-cpp` (device serial) | 10.8.0 | universal (x64 + arm64) |

Conclusions:

1. **An arm64 build of upstream Luban is not a real fix.** The app shell can be arm64, but every slice and toolpath job runs one of four Intel-only binaries under Rosetta, which macOS 28 removes. Upstream has published no newer engine versions on npm.
2. **Building the engines natively for arm64 is therefore the critical path**, for upstream and for the new app. Both packages are AGPL-3.0-or-later, so the source must be obtainable. The npm metadata gives no repository URL, so the next step is locating the source (ask Snapmaker, or check their GitHub org) and building it for arm64.
3. **Unchecked:** the GitHub releases page (not reachable from this session), so I can't say whether upstream ships an arm64 DMG; the Electron-side native modules other than `serialport`; behaviour on a real Mac.
4. Phase 2 (engine de-risk) moves up in priority, and may run before or alongside the toolkit spike. If the sources can't be found or built, the laser/CNC toolpath engine has to be reimplemented in Rust (the largest single risk).

## 12. Engine source search (2026-12-17)

Searched Snapmaker's GitHub org and the binaries' embedded strings (build paths, CI names). Read-only; nothing was built.

| Engine | Used by Luban for | Public source | Licence | arm64 macOS |
| --- | --- | --- | --- | --- |
| `LunarSlicer` | 3D slicing / support in the Lunar package | `Snapmaker/LunarSlicer` (C++, CuraEngine-based, last commit "add arm64", Apr 2025) | AGPL-3.0 | **CI builds macOS x64 + arm64**, signed zips attached to GitHub releases |
| `LunarMP` | model repair, check, simplify | `Snapmaker/LunarMP` (C++, CGAL/Boost/GMP) | **no licence file** | **CI has an arm64 job** (`macos-14`) plus arm64 fix scripts |
| `LunarTPP` | **laser and CNC toolpaths** | **none found** | unknown (binary is in an AGPL npm package) | none published |
| `LubanEngine` | 3D print slicing (`snapmaker-luban-engine`, imported in `src/server/slicer/slice.js`) | **none found** (older CuraEngine fork) | AGPL-3.0-or-later (npm metadata) | none published |

Conclusions:

1. **arm64 is feasible for slicing and mesh repair.** Snapmaker already builds `LunarSlicer` and `LunarMP` for arm64 in CI; the arm64 zips are on their GitHub releases but are not in the npm packages Luban uses. Next: build both from source on a Mac and confirm they slice and repair a test model. Whether `LunarSlicer` can replace `LubanEngine` (profile and setting compatibility) is **unverified**.
2. **Laser/CNC toolpaths are the blocker.** `LunarTPP` has no public source and no arm64 build. Options, in order: (a) ask Snapmaker for the source or an arm64 build (the npm package is AGPL, so source should be available on request); (b) reimplement toolpath generation in Rust, using Luban's own JS toolpath code (`src/server/lib/ToolPathGenerator`) and `LunarTPP`'s observable behaviour as reference.
3. **`LunarMP` has no licence file.** Before shipping or redistributing it, ask Snapmaker for a licence; do not assume AGPL.
4. Suggested first message to Snapmaker (needs your approval before sending): request the `LunarTPP` / `LubanEngine` source or arm64 builds, and a licence for `LunarMP`.

## 13. Re-scope: laser and CNC first (3D printing out of v1)

Decision from the owner: the app is primarily for **laser and CNC**, not the full Luban feature set. 3D printing is out of scope for v1 (a `LunarSlicer` sidecar can be added later). The only engine that matters is therefore `LunarTPP`, and the 2D editor becomes the heart of the UI, not the 3D viewport.

### What `LunarTPP` actually does (from its symbols and strings; unconfirmed in detail)
`LaserProcessorV1/V2`, `CNCProcessor` (incl. image toolpaths), `SVGProcessor`/`SVGSlicer`, `ImageProcessor`, `ToolpathProcessor`, Clipper polygon operations, libjpeg/libpng for raster input, JSON settings in, G-code out. Luban's own JS (`src/server/lib/ToolPathGenerator`, `ToolPath`, `GcodeGenerator`, ~2.7k lines, AGPL, ours to port) handles CNC relief/vector generation, SVG fill and G-code framing. Modes to cover: laser `bw`, `halftone`, `greyscale`, `vector`; CNC `vector`, `greyscale` relief, `mesh`/sculpt, rotation and 4-axis (later).

### Open-source alternatives (licence, stars and activity from GitHub search on 2026-12-17; quality unverified)

| Tool | Does | Licence | Fit |
| --- | --- | --- | --- |
| `sameer/svg2gcode` (Rust, 464 stars, active) | SVG vector paths to G-code for lasers/plotters/CNC | MIT | **Good base for laser vector**; no raster engraving or CNC pocketing |
| `jbuckmccready/cavalier_contours` (Rust, 246 stars) | 2D polyline offsetting and booleans with arcs | Apache-2.0 | **Core of CNC contour/pocket and tool compensation** |
| `aewallin/opencamlib` (C++, 564 stars) | 3D drop-cutter / waterline for relief and mesh CNC | LGPL-2.1 | Option for `sculpt`/mesh later; needs FFI (a Rust port `opencamlib-rs` exists but has 0 stars) |
| `aalarchiv/ivacam` (Rust, 16 stars) | DXF/SVG to G-code for mills, lasers, plasma | GPL-3.0 | Closest to a full CAM; small project, read it for ideas or reuse (GPL-3 can be combined with AGPL-3) |
| Rust `image`/`imageproc` + a dither crate | raster engraving | permissive | Raster modes are simple scanline code; **write ourselves**, no external engine |
| `LunarTPP` | everything above, Snapmaker-tuned | unknown source | **not shipped, used only as a reference** |

Other Rust laser/CNC projects exist (BurnCraft, cnc-craft, photoncam) but are young and unvetted; treat as reading material, not dependencies. I did not evaluate non-Rust tools in depth.

### Strategy
1. **No `LunarTPP` dependency in the product.** Build a Rust `luban-toolpath` crate from `svg2gcode` ideas, `cavalier_contours`, Clipper-style polygon ops and our own raster code.
2. **Use `LunarTPP` as a differential-test oracle.** The Linux binary can run here and the Intel Mac one runs under Rosetta on macOS 27. Feed identical SVG/raster/settings to it and to our crate, then compare path geometry, ordering, power/speed, passes and G-code framing. This de-risks the rewrite without shipping the binary.
3. **Match Snapmaker machine G-code conventions** (header metadata, laser power mode, Ray inline mode vs switch mode, coordinate systems); verify against real output files.
4. **The 2D canvas editor is now the main UI risk.** The toolkit spike (section 8) is re-weighted: 2D editor feasibility 35%, 3D viewport (CNC simulation only) 10%, rest unchanged proportionally. This raises the odds of the Tauri fallback.

### Revised phases (supersede section 7)

| # | Phase | Output | Est. |
| --- | --- | --- | --- |
| 0 | Stopgap and engine check | done (sections 11, 12) | done |
| 1 | Toolkit spike, editor-first | 2D canvas (SVG import, select/move/scale, text) plus a toolpath preview in each candidate | 2–3 wks |
| 2 | Toolpath PoC and oracle harness | Rust crate: SVG vector to laser G-code; test harness that diffs against `LunarTPP` on sample files | 3–4 wks |
| 3 | Foundations | workspace, CI, signing, Signal theme, app shell, machine profiles (laser/CNC machines only) | 3 wks |
| 4 | **Laser v1** | editor, vector cut/fill, `bw`/`halftone`/`greyscale` raster, material presets, preview/simulation, export G-code | 8–10 wks |
| 5 | Connection and send | SACP/SSTP/serial, file transfer, job control, camera aid | 4–6 wks |
| 6 | **CNC** | contour/pocket/profile with tool library, relief (greyscale), tabs/ramping | 8–10 wks |
| 7 | Ray, rotation/4-axis, mesh/sculpt, project-file import | remaining workspaces | 6–8 wks |
| 8 | Beta | a11y, performance, macOS 27 soak | 4 wks |

Rough: **laser v1 in ~5–6 months, laser + CNC in ~9–12 months** (1–2 developers). These replace the earlier estimates.

### Updated decisions needed
1. Confirm laser/CNC-only scope for v1 (3D printing later or never).
2. Which Snapmaker laser/CNC machines and modules do you own (A150/A250/A350, 10W/1.6W laser, CNC module, Artisan, J1, Ray)? Decides the oracle test files and the G-code conventions to verify.
3. Product name, platforms (macOS only first?), extend or fork Signal.

### Owner hardware and test matrix (reported 2026-12-17, "I think": confirm the details)

| Item | Luban definition (`src/app/machines/snapmaker-a350.ts`, `snapmaker-2-toolheads.ts`) |
| --- | --- |
| Snapmaker 2.0 **A350** | identifier `Snapmaker 2.0 A350` (covers A350/A350T/F350); size 320 x 350 x 325 mm; laser work range up to 345 x 357 x 334 mm |
| **10W high-power laser** | toolhead `levelTwoLaserToolheadForSM2`, config `laser/a350_10w`, **`supportCameraCapture: true`**, run-boundary mode "Laser Spot" |
| **CNC module** | `standardCNCToolheadForSM2` (standard CNC; confirmed by owner). The 200W high-power module is out of v1 |

Scope consequences:

1. **v1 targets exactly this machine**: A350 + 10W laser (with camera aid) + CNC. Other Snapmaker 2.0 sizes, the 1.6W/20W/40W lasers, Artisan, J1 and Ray stay out of v1 (their definitions are data and can be added later).
2. **Camera aid** (laser camera capture: photograph the bed, place artwork on the material) is in v1 laser scope. It is a laser-specific feature of the 10W module and needs its own phase 4 item; check `src/app/ui/widgets/LaserCameraAidBackground` and `LaserSetBackground` as the reference.
3. **Reference files:** generate 10 to 15 laser and CNC jobs with Luban on your machine (vector cut, vector fill, bw, halftone, greyscale; CNC contour, pocket, relief) and keep the SVG/image, the settings and the resulting G-code as the oracle set. Real G-code from your own machine is a better truth than `LunarTPP` alone.
4. **Machine connection:** correction after reading Luban's code: the A350 (Snapmaker 2.0 series) is reached over plain HTTP on port 8080 (`SstpHttpChannel`: connect with a token the touchscreen confirms, status, file upload, start/pause/stop), not SACP. SACP (port 8888, framed packets with CRC8 and checksum) is for the Artisan, J1 and Ray. The connection work in phase 5 only needs this machine at first.
5. Safety: the first real burn/cut tests need a plan (scrap material, enclosure, eyewear, an attended job). Never run generated G-code on the machine before it has been reviewed.

Open questions: A350 vs A350T/F350 (enclosure), and whether you can run Luban on a Mac to export reference files.

## 14. Phase 2 PoC results: laser vector toolpath in Rust (2026-12-17)

Code: `poc/toolpath-rs` (see its README). A Rust crate turns an SVG into the same toolpath JSON as the reference engine (`LunarTPP`) for laser *vector* jobs, and a differential test compares the two on 26 jobs.

Outcome:

1. **Feasible.** Vector laser toolpaths from open-source parts (`usvg`, `kurbo`) reproduce the reference engine: 26/26 jobs meet the hard requirements (same paths, closedness, direction, header, speeds, power, bounding box, time within 4%) and 25/26 match its path order and entry points exactly. Polygon jobs are command-for-command identical.
2. **A rewrite does not need `LunarTPP`'s source.** Its behaviour can be learned from output on our own files. Rules found this way: coordinates in mm centred on the canvas with Y up; closed paths enter at the vertex nearest the previous path; the path chain is emitted in reverse; `S` = floor(power% x 255); the bounding box includes the origin; multi-pass is **not** done by the engine (it is applied later in Luban's JS G-code stage).
3. **Honest limits.** The first 12 unseen cases passed the hard requirements in 7 of 12 before three fixes, so a fresh batch is needed for an unbiased figure. The reference's ordering heuristic is more complex than nearest-neighbour (one 10-path case differs). The machine header lines (`M2000 ...`) were copied, not understood. Nothing has run on a real A350.
4. **Not covered yet:** fill mode, `bw`/`halftone`/`greyscale` raster modes, rotation/flip, text, multi-pass, G-code text output, CNC, camera aid.

Effect on the plan: the largest unknown in the laser path (can we replace `LunarTPP`?) is answered "yes for vector"; raster engraving and CNC remain to be shown. Suggested next steps, in order: (a) raster `bw`/`greyscale`/`halftone` against the oracle, (b) G-code text output compared with Luban's own generator and, if available, real exports from your machine, (c) CNC contour/pocket with `cavalier_contours`, (d) a fresh blind validation batch.


## 15. Phase 2 PoC results: laser raster in Rust (2026-12-17)

Code: `poc/toolpath-rs/src/raster.rs`, test `tests/raster_oracle.rs` (details in the crate README).

1. **`bw` and `greyscale` raster engraving are reproduced exactly:** 20/20 oracle cases give an identical command sequence (all eight dither kernels, up/down/mixed scaling, three grey conversions, invert, threshold). No source of `LunarTPP` was used; the rules came from probing it on synthetic images.
2. **Honest limits:** the last 6 cases were a blind check; 5 of 6 passed first time and the sixth revealed two bugs (float32 grid size, Luster conversion order), so no number is unbiased any more. The **time estimate is not modelled** (up to 38% off).
3. **Not covered:** halftone, `greyscale-dot`, vertical scan, brightness/contrast/whiteClip, alpha, flip/rotation. Luban's own JS image processing is preview-only and not needed for output.
4. Consequence for the plan: the closed engine is replaceable for vector and raster laser jobs; remaining laser work is halftone/dot mode and the G-code text stage. CNC toolpaths are the larger open item.


## 16. Phase 2 PoC results: CNC toolpaths in Rust, path mode (2026-12-17)

Code: `poc/toolpath-rs/src/cnc.rs`, test `tests/cnc_oracle.rs`.

1. **CNC path-following jobs are reproduced exactly:** 24/24 oracle cases give an identical command sequence; the time estimate is within 4.4% with an empirical model.
2. **Blind check:** 6 of 8 new cases passed first time; both failures came from one rule (a closed two-point subpath returns to its start). No unbiased number is left after the fix.
3. **Not covered, and the harder part:** `outline` (offset by the tool radius with round joins, 14 chords per 90 degrees, entry vertex unexplained), `pocket`/`fill` (inset + hatching, a lift between every row), tabs, V-bit tools, curve flattening parity. These need an offsetting library (`cavalier_contours`) and more probing; the reference's exact behaviour there is a bigger risk than for path mode.
4. Safety reminder: nothing generated here has been run on a machine. The first cut must be an attended test on scrap material with the Z zero and stop height checked.


## 17. Phase 2 PoC results: CNC outline and pocket (2026-12-17)

1. **`outline`: 10/10 identical.** The reference's contour is Clipper 6's round offset with arc tolerance 0.0025 mm. An open-source Rust port (`solidmesh-clipper`, BSD-2) reproduces ring start, ring order and arc chords, so no custom offsetting code is needed.
2. **`pocket`/`fill`: 15/15 match** (within 2.5 micrometres, and ignoring repeated unchanged axes). Rules: inset by the tool radius, horizontal hatch rows at multiples of the step-over from the canvas bottom, alternating direction, then the inset contour edge by edge; holes ignored, overlapping shapes unioned.
3. **Blind check:** 5/5 outlines and 4/5 pockets identical on random regular polygons (the fifth was fixed by computing the hatch from the untruncated inset). One reference habit remains unexplained (a repeated axis word) and one 2 micrometre row-end deviation.
4. **Reference habits worth knowing:** holes in a pocket are ignored; the hatch grid is tied to the canvas, not to the shape; a pocket plunges and lifts for every row and every contour edge, which is slow on a real machine. A cleaner implementation can improve on this once the output is trusted (continuous rows, helical entry, ramping), but that changes the output and needs its own verification.
5. **Still open for CNC:** tabs, V-bit and ball-nose tools, curves (circle = coarse 16-gon in the reference), anchor options, rotary and relief carving. Safety remains unchanged: the first real cut must be an attended scrap test.


## 18. Phase 2 PoC results: G-code text stage (2026-12-17)

1. The last stage between toolpath and file is small, deterministic JavaScript. It is ported to Rust (`poc/toolpath-rs/src/gcode.rs`) and is **byte-identical to Luban's own code on 72 jobs**, including GRBL, multi-pass, offsets and the header.
2. Together with sections 14 to 17 this gives a complete **SVG/image -> toolpath -> G-code** path in Rust for laser vector, laser bw/greyscale raster and CNC path/outline/pocket, each checked against the reference. The whole chain still has no machine verification.
3. Gaps before a usable job pipeline: halftone and dot-mode raster, tabs and other tools for CNC, multi-toolpath files, thumbnails, curve flattening parity, G-code analysis/preview, and the machine connection (SACP over Wi-Fi/serial).
4. Next verification that matters most: export 10 to 15 real jobs from Luban on the owner's Mac and diff our full output against them, then a supervised first burn/cut on scrap.


## 19. UI toolkit spike (2026-12-17)

Code: `poc/ui-spike-slint` (screen + screenshot `screenshot.png`), `poc/ui-spike-egui` (canvas cost only).

**What was built:** one realistic screen in Slint with the Signal tokens (colours, radii, Geist at 12/14/16/20 px, 1 px hairlines, the segmented control, fields, primary button and badges re-mapped as in section 13: success = connected, warning = not verified on a machine, red unused). Its canvas shows a real CNC pocket toolpath from the Rust crate.

**Findings (measured here, Linux, software rendering, no GPU):**

| Question | Slint | egui |
| --- | --- | --- |
| Signal tokens | A `global Signal` holds every token; components (button, badge, segmented control, field) took about 120 lines, and the result reproduces the design closely | Possible through `Visuals`/styles, but spacing, radii and hairlines are code, not markup |
| Canvas for toolpaths | No immediate-mode canvas: draw into an image (tiny-skia here: 200k segments in 55-75 ms) or embed a wgpu texture | `Painter` is a natural fit; 200k segments cost 63 ms CPU to tessellate, then GPU draws them |
| Frame cost of the chrome | 5 ms full 1280x800 frame on one CPU thread | not measured (needs GPU backend) |
| Licence | GPLv3 or royalty-free or commercial: compatible with this AGPL project | MIT/Apache |
| Text, IME, accessibility, native menus | Documented support (AccessKit, native menu bar) but NOT verified on macOS | Weaker text editing and accessibility, as documented; not verified |

**Both need the same fix for big jobs:** a custom GPU or level-of-detail canvas (cull to the viewport, merge segments, cache). 200,000 segments exceed a 16 ms budget on the CPU in either toolkit.

**Recommendation (to be confirmed on a Mac):** Slint for the application shell (forms, lists, panels, theming from tokens), with a dedicated canvas (wgpu texture or cached tiny-skia layers) for the toolpath and G-code preview. egui stays the fallback if the canvas dominates the UI. Tauri was not tested; it would reuse the Signal web components directly but reintroduces a web runtime, which is what the Rust rewrite aims to avoid.

**Open before deciding:** run the spike on macOS (text rendering, HiDPI, window chrome, menu bar, VoiceOver), measure pan/zoom with input, and check how Slint handles the Signal focus ring (2 px, offset 2 px) and keyboard navigation. Product name "Rustmaker" in the screenshot is a placeholder.

**Update: macOS spike prepared.** `poc/ui-spike-slint` now also runs as a window (winit + femtovg): pan and zoom on the canvas, a native menu bar element, a keyboard focus ring in the Signal style (2 px, 2 px offset), AccessKit enabled. It type-checks for `aarch64-apple-darwin` here, but has not been run on a Mac. `MACOS-CHECKLIST.md` lists 10 checks and what to send back. No decision on the toolkit should be made before those results.

**macOS results (owner, MacBook Pro 14" 2023, M2 Pro, 32 GB, macOS 27.2.1, rustc 1.94.0, Slint 1.18.1).**
The build needed a lockfile pin: Slint 1.19 requires rustc 1.95 and `parlance` 1.96, so the crate now sets `rust-version = "1.94"`.

| Check | Result |
| --- | --- |
| 1 Retina text | pass |
| 2 Native menu bar | pass |
| 3 Zoom | pass (two-finger scroll; an earlier note about three fingers was a misreport) |
| 4 Pan | pass |
| 5 Resize | **fail**: the window was fixed-size (root `width`/`height` set). Fixed in the next commit, not re-tested on a Mac |
| 6 Keyboard | Tab and the 2 px focus ring work; **fail**: Space/Return/click did nothing, because the FocusScope sat above the TouchArea. Fixed, not re-tested |
| 7 Typing | umlauts pass; the emoji picker could not be opened; Japanese IME not tried |
| 8 VoiceOver | not tested (owner: not needed now) |
| 9 Dark mode | pass |
| 10 Idle CPU | pass (Activity Monitor: 0.0 % CPU, 6 threads) |

Redraw time (software canvas, tiny-skia): 0.8 ms zoomed out, 1.4 ms at maximum zoom, 85 segments. The label was empty at startup (fixed). Canvas was drawn at 1x on a Retina display; the next commit draws at the window scale factor.

**Follow-up on macOS (owner-tested).** Resize and the Generate button (click, Space, Return) work after the fixes. The button recomputes the toolpath from the form; invalid values disable it and mark the field; each broken field has a reset to its last valid value; fields a mode does not use are hidden and not validated. All of this works on macOS 27.2.1. Still untested: the emoji picker, Japanese input (IME) and VoiceOver. Toolkit status: Slint holds up for the shell on macOS; the toolpath canvas stays a CPU-drawn image (0.8 to 1.4 ms for 85 segments).

**CNC view (Linie / Außen / Innen / Tasche).** The mode switch now has four options, like Shaper Studio's on-line, outside, inside and pocket. *Innen* is new in the Rust crate (`inside_rings`): each closed shape is shrunk by the tool radius with round joins. The reference engine has no inside mode, so it is checked by geometry (`tests/cnc_inside.rs`: ring inside the shape, one radius from the edge, too-narrow shapes give nothing), not against an oracle. The preview shows the design (grey), the tool footprint (translucent band as wide as the tool) and the tool path (blue line). The footprint is drawn up to 3000 segments (about 27 ms); above that only the centre line is drawn (63 ms at 200k). Not done yet: climb vs conventional direction, holes in inside mode (shapes are treated one by one), tabs, rapid moves in the preview.

**CNC view, second round (SVG import, direction, tabs, holes, rapids).**
- *Datei > Öffnen* loads an SVG (native dialog on macOS/Windows; `--svg=PATH` everywhere). The size comes from the file's own width/height; files over 10 MB or 2000 mm and files without paths are refused with a message. Text in an SVG is not read: it has to be converted to paths first.
- *Gleichlauf / Gegenlauf* for Außen and Innen: climb means the wall being cut is on the left of the travel direction (clockwise spindle). Tested by ring orientation on squares and plates with holes. Not tested on a machine.
- *Stege* (holding tabs) for Linie, Außen and Innen: N tabs, width and height, spread evenly by path length and only on passes deeper than the tab top; the preview shows them in amber. Checked by replaying the G-code (lifts per tab, length at each depth).
- *Innen* now respects holes (a plate with a hole is cut inside the plate and round the hole).
- *Eilgang* toggle shows the rapid moves as dashed lines; arrows show the travel direction.
- The oracle tests are unchanged: direction and tabs default to "native" and "none" in the Rust crate. The UI uses Gleichlauf by default, so its Außen output deliberately differs from the reference engine's ring order.
- Not done: tabs in Tasche, direction in Tasche, ramped entry, and the first real cut with tabs must be a supervised test on scrap.

**Fixes after the owner's first test of the second round.** (1) A field could not be typed into once it was empty: the text input collapsed to zero width. Every field now has a minimum width and the whole box focuses it; an empty "Stege" field means no tabs. (2) *Tasche* ran its rows straight over holes and islands, as the reference engine does: it ignores the inner outlines of a shape. The UI now uses `islands: true`, which shrinks the region with nesting-aware offsets (holes grow by the tool radius) and hatches around them. Reference mode stays the default in the crate, so the oracle tests are unchanged. Checked on a plate with a rectangular and a round hole (no cut point inside the keep-out zone, rows split on both sides of the hole).

## 20. Form builder: combine and cut shapes in place (steps 1 to 4 built; owner has tried selection, operations and save, not the dragging yet)

Wish (owner): a shape editor like Shaper Studio's, to combine SVG shapes or cut one out of another for quick fixes without leaving the app.

**Feasible.** The Clipper library we already use for offsets and pockets also does the four boolean operations (union, intersection, difference, XOR; `ClipType` in `solidmesh-clipper`, the top-level API has `union` and `intersect`, the Clipper 6 module the rest). It runs on integer coordinates, so the precision is whatever scale we pick (the offset code already uses 100 000 units per mm).

**What it covers (v1 of the editor)**

| Part | Plan |
| --- | --- |
| Operations | Vereinigen (union), Abziehen (first selected minus the others), Schneiden (intersection), Ausschließen (XOR) |
| Selection | click a shape (hit test against the polygon, even-odd), Shift for several, rubber band; selected shapes get a highlight and handles |
| Primitives | rectangle, circle/ellipse, polygon, slot (rounded rectangle) for mounting holes and cut-outs |
| Transform | move, scale, rotate, mirror with handles and numeric fields in mm; snapping to the 10 mm grid and to other shapes' corners |
| Undo/redo | a stack of snapshots of the shape list (shapes are small) |
| Save | write the edited design back as SVG (paths only), so it can be reopened here or elsewhere |

**Design decisions**
- A `Design` (list of shapes, each a set of rings with the even-odd rule) replaces the SVG text as what the toolpath code receives. The CNC code already works on flattened rings, so the toolpath side only needs an adapter. The holes logic added for Innen and Tasche already treats nesting depth as hole/outer, which is exactly what boolean results look like.
- Curves are flattened (0.01 mm tolerance) when a shape takes part in an operation; untouched shapes keep their original path. After an operation a circle is a polygon with many corners. The G-code is a polyline either way, so this does not change the cut; it only makes the saved SVG larger. Refitting curves is not planned.
- Open paths cannot take part in an operation (no inside). The editor refuses them with a message and offers "Pfad schließen".
- Text is not supported (no font data); it has to be converted to paths in the drawing program first, same as for import today.

**Tests planned** (no machine needed)
- Area identities on random polygons: area(A ∪ B) = area(A) + area(B) − area(A ∩ B); area(A − B) + area(A ∩ B) = area(A); XOR = union − intersection.
- Operations on shapes with holes and on touching or identical shapes (the usual Clipper edge cases); the result must feed the existing Innen/Tasche code and leave its holes standing.
- Undo/redo returns the exact earlier design; saving and reloading gives the same rings.

**Steps**
1. Rust crate: `Design`, the four operations, primitives, transforms, SVG writer, with the tests above (no UI). Size: medium. **Done** (`toolpath-rs/src/design.rs`, 17 tests). Rings are classified as holes by a majority of their corners, because the two halves of an xor touch at corners.
2. UI: selection and hit testing on the canvas, operation buttons, undo/redo. **Done in the spike** (click selects the topmost shape, Shift/Ctrl/Cmd-click toggles, click on empty space clears; the first selected shape is the base and drawn with a solid outline, the others dashed; buttons Vereinigen, Abziehen, Schnittmenge, Ausschluss, Löschen, Rückgängig, Wiederholen; the toolpath is recomputed after every edit; a drag only pans after 4 px, so a click never moves the view). Not yet: rubber-band selection, keyboard shortcuts (Delete, Cmd-Z), a count of removed slivers beyond the status line. Size: large (the canvas is a custom drawing, so selection, handles and cursor feedback are ours to build).
3. UI: primitives, transform handles, numeric fields, snapping. **Numeric part done in the spike**: tab "Formen" with Rechteck/Kreis/Langloch by size and centre, and Verschieben/Drehen/Skalieren/Spiegeln of the selection about the middle of its bounding box (all undoable). **Dragging done too**: press on a shape and drag to move it (the whole selection moves together), eight grips scale (corners keep proportions, edges stretch one way, never flipping), a knob above the box rotates (snaps to 15° steps), empty space pans, a press that moves less than 4 px is a click. Moves snap to edges, middles and the document centre of other shapes within 6 px, with pink guide lines; the toolbar button "Einrasten" turns it off. One undo step per drag. While dragging only the design is shown, the toolpath is recomputed on release. Geometry is in `src/drag.rs` (unit tested); `--simulate` replays scripted pointer events through the real window as a regression check. Open: snap to the grid and to corners of other shapes, keyboard nudging, Esc to cancel a drag. Size: large.
4. Save as SVG (**done**: Datei > Speichern unter, writes `Design::to_svg`, curves become fine polylines; a ring counts as a hole only when none of its corners is clearly outside the plate) , polish, a first pass with the owner's real files. Size: small.

**Risks**
- Hit testing and handles on a custom canvas are the bulk of the work, not the geometry.
- Boolean results on nearly touching shapes can leave tiny slivers; a cleanup step (drop rings below a minimum area, 0.01 mm²) is needed and must be visible to the user.
- Stroke-only SVGs: the toolpath code treats every closed path as a shape. An editor needs to say so clearly, because in a drawing program an outline and a filled shape are different things.

**Open questions for the owner**
- Which operations do you use most (my guess: Abziehen for holes and slots, Vereinigen for joining parts)?
- Is saving back to SVG enough, or do you also need DXF?
- Is a rounded-rectangle/slot primitive enough for cut-outs, or do you want free drawing with the pen too?

Order: after the laser mode, or before it. The owner decides; the CNC view is in good shape to build the editor on.


## 21. Laser mode, first slice (built in the spike, not tried on a Mac or a machine)

A switch CNC | Laser in the top bar. The laser panel has two modes:
- **Linie**: burns along every line of the drawing, with the form builder's edits applied. Power, speed, passes (with a focus step per pass, as Luban's multi-pass does).
- **Bild**: engraves a PNG or JPEG (30 MB, 12000 px limits): black and white with a threshold, or dithered greyscale; dark or light burns; line interval 0.05 to 1 mm; width and centre position. The canvas shows the burn bitmap placed on the document.

Same form behaviour as CNC: bad fields turn red with a "Zurücksetzen" link, the button is disabled while the form is invalid, fields that do not apply are hidden.

**G-code** (Datei > G-Code speichern, `.nc`): Marlin flavour for the A350 with the 10 W laser, built by the byte-checked G-code stage. The work origin is the middle of the document, so the laser has to be set there on the machine. The header carries "NOT VERIFIED ON A MACHINE". Safeguards:
- a job larger than the 320 x 350 mm work area is refused with the reason;
- changing any laser field withdraws the saved plan, so the file can never differ from the shown preview;
- the first line of the panel is a warning: scrap material, low power, supervised, eye protection.

**Füllen** (added afterwards): parallel hatch lines inside the closed shapes, at a line interval of 0.05 to 1 mm and an angle of 0 to 179 degrees. Holes stay empty (even-odd inside each shape, so a ring inside another is a hole, as in the CNC modes), overlapping shapes are merged so nothing is burnt twice, rows alternate direction. The lines go through the same engine, G-code stage, bed check and time model as "Linie". Not done: overscan at the row ends, outline plus fill in one job (run "Linie" as a second job), cross-hatching.

**Raster (halftone)** (added afterwards, image mode): a 45 degree dot screen, dots grow with darkness, cell width 0.2 to 10 mm (at least twice the line interval). This is our own feature, so there is no reference output to compare against; it is tested for exact white/black and about 50 % burn at mid grey. Whether the dots look good at the 10 W laser's spot size is only found out by a test burn.

**Ebenen** (power per layer, line mode): every shape sits on laser layer 1, 2 or 3 (switch "Laser-Ebene der Auswahl" in the Formen tab; undoable; operations keep the first picked shape's layer). Layer 1 uses the main power, speed and passes fields, layers 2 and 3 get their own three fields, shown only while a shape uses the layer and only checked then. Each layer is planned as its own toolpath and the layers run in order 1, 2, 3 after one header (`; Layer n: power, speed, passes` comments mark them; the header shows the highest power and speed). On the canvas layer 2 is tinted red and layer 3 blue (laser mode only; the laser's own burn lines keep their colour on top). Not done: fill and image modes ignore layers. Saved SVGs keep the layers: once any shape is off layer 1, every path gets a `data-layer` attribute (1 to 3) and a colour (black, red, blue) so Preview shows them; reading the file back goes by the attribute, path by path, so holes stay holes. A file without layers stays a plain SVG. Other programs ignore the attribute. Not checked on a machine: the layer joints repeat the same set-up lines and return to the origin between layers.

**Foto als Unterlage** (camera placement, offline slice): Datei › Foto als Unterlage (or the Formen tab) opens any photo of the material, for example one taken with the A350's camera in Luban or with a phone. You click its four corners of a rectangle of known size (top left, top right, bottom right, bottom left; typed width and height in mm), and a perspective transform flattens the photo to millimetres and lays it under the shapes at 60 % opacity. The middle of the rectangle is the work origin, "Foto X/Y" shifts the photo, so the origin can sit on any point of the material: set the laser's work origin on that point of the real material. Only perspective is corrected. Lens distortion (the camera is wide-angle) is not, so accuracy drops towards the edges of the photo: check with a low-power outline burn or a dry run before trusting it. Not done: talking to the camera itself (needs the machine connection, SACP), correcting lens distortion, keeping the photo in the saved file.

Still open for laser: run-boundary framing, and above all one supervised test burn on the real machine to check the origin, the `M2000` set-up lines copied from the reference output, and the power scale. Source for the "unconfirmed" lines: see the comment in `laser_vector_toolpath`.

## 22. Machine connection (first slice, `poc/machine-link`)

Read from Luban's `SstpHttpChannel` (the A350 speaks HTTP, see section 4 above): `POST /api/v1/connect` (form body `token=...`, the first time the touchscreen asks the person to confirm and the reply carries a token to keep), `GET /api/v1/status?token=`, `POST /api/v1/upload` (multipart `token` and `file`), `POST /api/v1/disconnect`. The crate `machine-link` implements exactly these and a command line probe, `machine-probe HOST [TOKEN]`, that connects, prints the machine's reply and status, and disconnects.

**On purpose there is no start, pause, stop or any G-code execution.** Sending a file puts it on the machine; starting is done at the touchscreen, where the person can see the work area, the origin and the material.

Tested against a mock machine written from the same reading of Luban's code (6 tests, plus the probe against a small Python mock), so this proves our requests match what Luban sends, not that a real A350 answers as expected. The reply fields (series, headType, status keys) are unknown until the probe has run against the real machine; the first step is to run it and send back its output (without the token).

**App panel** (built): the inspector has a third tab, "Maschine": address field, Verbinden (the app waits up to a minute for the touchscreen confirmation), the machine's own description (series and tool head), a Status button (position, state) and "Auf Maschine übertragen", which uploads the G-code of the current laser preview under a plain file name (letters, digits, dash, underscore, `.nc`). The header badge now shows the real connection state. The address and the token are kept in `~/.rustmaker-machine.json` (readable by the user only) so the touchscreen only has to confirm once. Safeguards: the upload is refused when the machine reports another tool head than the 10 W laser (head type 4 in Luban's table: 1 printing, 2 CNC, 3 1.6 W laser, 4 10 W laser, ...), when the job is bigger than the bed, and when there is no fresh preview. All network calls run in the background so the window never freezes. The whole path (connect with the touchscreen wait, head check, status, upload of the real file) was run in the real window under a virtual display against the mock machine, not against an A350. The upload also takes CNC jobs (see section 23), each only to a machine that reports the matching head. Not done: a progress display for running jobs, camera pictures.

## 23. CNC G-code export

"G-Code speichern …" in the CNC panel (and the upload in the Maschine tab) writes the current CNC toolpath as a `.cnc` file for the A350 with the standard CNC module, through the same G-code text stage that was compared byte for byte with Luban's JavaScript on 54 CNC jobs (header `cnc`, tool head `standardCNCToolheadForSM2`, Marlin flavour, origin centre, work area 320 x 350 mm). The toolpath itself comes from the CNC code that was compared with the reference engine on 54 jobs, plus our own additions (direction, tabs, holes in pockets), which were not.

What the file does, and what the app tells the person next to the button: X/Y zero is the middle of the document, Z zero is the top of the material, the spindle starts with `M3 P<percent>`, rapid feed is 1500 mm/min, safe height 80 mm. The header says NOT VERIFIED ON A MACHINE.

Safeguards: a path larger than the work area is refused; the G-code is withdrawn as soon as a field changes (or the shapes change under an invalid form) until the toolpath is recomputed; the upload checks the head the machine reports (CNC job to the CNC head only, laser job to the 10 W laser only).

Fields added afterwards: cutting feed (10 to 3000 mm/min), plunge feed (10 to 1000), depth per pass (0.05 to 25 mm, at most 200 passes) and spindle power (1 to 100 %, written as `M3 P<n>`). The defaults (300, 300, 1 mm, 100 %) are Luban-style guesses, not a recommendation for any material: the right values for wood, plastic or aluminium depend on the tool and the machine, and the person has to choose them. Not done: rapid feed as a field, ramped entry, a G-code preview, a tool library with suggested values per material.

## 24. G-code preview

"G-Code ansehen" (CNC and laser panels) shows the text that would be saved or uploaded, and draws the canvas from that text, not from the toolpath: `gpreview.rs` parses the finished file (modal G0/G1, G90/G91, M3/M4/M5, S power) into cutting moves and travel moves. That makes it an independent check between toolpath and file. The side panel lists line count, path length, XY and Z range, and warnings: unknown codes (G2/G3 arcs are not drawn), motion larger than the 320 × 350 mm bed, CNC rapid sideways inside the material, cutting before M3, deeper than the form's depth, spindle or laser still on at the end, a laser file that never burns. Long files show the first 600 and last 100 lines. Editing is locked while the view is open. "No findings" is not a safety statement: the first run is still a supervised scrap test.

## 25. Keyboard shortcuts

On the canvas: arrow keys nudge the selection 1 mm (Shift: 10 mm, one undo step each), Cmd/Ctrl+A selects all, Cmd/Ctrl+D (or the "Duplizieren" button) copies the selection 5 mm up and right and selects the copies, Cmd/Ctrl+Z undo, Shift+Cmd/Ctrl+Z or Cmd/Ctrl+Y redo, Delete/Backspace deletes the selection, Esc abandons a drag and restores the shapes without an undo step. Clicking the canvas takes keyboard focus; text fields keep their own keys. Disabled while the G-code view is open.

## 26. Align

Formen tab › "Ausrichten": with two or more shapes selected, left / centre / right and top / middle / bottom move each shape so that edge (or centre) lines up with the same edge of the whole selection's box. One undo step. Distribute and align-to-bed are not built.

## 27. Selection box

Shift-, Ctrl- or Cmd-drag from empty canvas draws a dashed blue box; every shape whose bounding box touches it is selected, added to what was selected before. A plain drag on empty space still pans. Touching means bounding boxes overlap, so a shape inside another's hole counts as hit.

## 28. Figma-style layout

Three columns like Figma instead of a floating card plus inspector: left a layer list ("Ebenen": one row per shape with a short description, laser layer colour dot, click selects, Shift/Ctrl/Cmd-click adds), in the middle a tool row (combine, subtract, intersect, exclude, duplicate, delete, undo, redo, snap) above a full-bleed canvas, right the properties with an underlined tab strip (Werkzeugweg, Form, Maschine). Controls are denser (32 px fields and buttons, 13 px type). Minimum window width is now 1100 px. Shape names are plain "Form n" for now; renaming and reordering are not built.

Update to 28: "Langloch" is gone as its own shape. A rectangle has an "Eckenradius" (0 = square; half the short side = a slot). The canvas accent (selection, toolpath, tool swath, selection box) is a muted slate blue (#5b6f8f) instead of the bright #1f62e0; the Signal focus ring keeps its blue. Laser layer 3 stays bright blue so layers remain distinguishable.

Update to 28: with one plain or rounded rectangle selected, the Form tab shows "Eckenradius der Auswahl" and a "Setzen" button. The radius is read back from the outline itself (so it works after saving, loading and moving), the size, place and laser layer stay, one undo step. Rotated rectangles and rectangles that have been combined with other shapes are not recognised.

Update to 28: moving, mirroring and scaling (handles or the Skalieren field) a rounded rectangle rebuilds it from its new box with the same corner radius, so width and height change separately from the radius and the fields stay. Rotating turns it into a plain outline (no more radius field). The two flaky tests were a shared temp folder name; fixed.

## 29. Dark theme

All Signal tokens have a dark value (panels #1c1c1e, canvas #141414, text #f2f2f2, lighter focus blue and status colours). Ansicht › Erscheinungsbild: wie das System (default, follows macOS), hell, dunkel; the choice is kept in `~/.rustmaker-theme`. The canvas is drawn with its own dark palette (grid, shape tints, layer tints, slate-blue accent lightened, laser orange lightened), and redraws when the theme flips. `--dark` forces it for headless screenshots. Not checked: the laser layer tints and photo backdrop in dark, and the macOS system switch at runtime.
