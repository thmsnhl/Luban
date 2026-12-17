# luban-toolpath-poc

Proof of concept for the laser/CNC-first rewrite (see `docs/plans/alternative-app-plan.md`, sections 13-14).
Turns an **SVG into a Snapmaker laser vector toolpath** in Rust and checks the result against Snapmaker's
reference toolpath engine (`LunarTPP`) on 26 test jobs. It is a feasibility study, not a usable tool:

| Implemented | Not implemented |
| --- | --- |
| SVG paths, curves, arcs, shapes, groups/transforms (via `usvg`); curve flattening (`kurbo`) | fill mode, raster modes (bw/halftone/greyscale), CNC |
| scale to mm, centring on the canvas, Y flip | multi-pass, rotation/flip of the model, text, camera aid |
| path ordering and entry points like the reference (25/26 cases) | G-code text output (the JSON matches the reference's; Luban's JS turns it into G-code) |
| speeds, laser power, A350 10W header (copied, meaning unverified), time estimate | anything verified on a real machine |

```bash
cargo test -- --nocapture                      # 26 reference cases + analytic checks
cargo run -- oracle/cases/square.svg 20 20     # width and height in mm; optional: work jog power%
```

## How the check works

`oracle/cases/*.svg` and `*.case.json` are our own test inputs. `*.expected.json` is what the reference engine
produced for them (`oracle/run_oracle.py <path-to-LunarTPP>` regenerates them; the engine binary is **not**
in this repository, fetch it from the npm package `@snapmaker/snapmaker-lunar`). `tests/oracle.rs` then requires,
for every case: the same subpaths (geometry, closedness, direction), the same header/footer, speeds and laser
power, the same bounding box and a time estimate within 4%. Exact subpath order and entry points are
counted separately and guarded against regression. `tests/analytic.rs` checks our curve flattening against
exact circle geometry, independent of the reference.

## Results (2026-12-17)

* **26/26** cases satisfy the hard requirements; **25/26** match the reference's order and entry points exactly.
  Polygon cases are command-for-command identical (coordinates within 1 micrometre).
* **Honesty about the 12 "blind" cases:** the first run of those 12, written after the rules had been fitted
  on 14 earlier cases, passed the hard requirements in 7 of 12. The failures led to three fixes (open-path
  direction, an empirical time overhead, a test bug), so those 12 are **no longer blind**. A fresh batch would be
  needed for an unbiased number.
* **Known differences**
  * Ordering: a plain nearest-neighbour chain reproduces the reference everywhere except one 10-path case
    (`blind_07`, two steps pick the second-nearest path). The reference's heuristic is more complex.
  * The reference flattens curves coarsely (a 4 mm radius circle becomes a 16-gon, chord sag 0.08 mm); we are
    finer (<= 0.0025 mm). It also draws a `<circle>` element counter-clockwise from another start point; Luban
    pre-converts shapes to paths, so we do not copy that (`blind_09`, marked `known_difference`).
  * Time estimate = constant-speed model + `0.061 s + 0.045 s per subpath`, fitted empirically (max residual
    0.034 s). The physical cause is unknown.
  * Multi-pass (`multiPasses: 2`) leaves the reference's toolpath unchanged: passes are applied later, in
    Luban's JS G-code stage, which is not part of this PoC.

## Raster engraving (`src/raster.rs`, `tests/raster_oracle.rs`)

Image to burn bitmap to scanlines for modes `bw` and `greyscale` (all eight error-diffusion kernels), horizontal
`greyscale-line` movement. `oracle/run_oracle_raster.py <LunarTPP>` regenerates the 20 cases (synthetic PNGs made by
the script; the engine is not in the repo).

* **20/20 cases command-for-command identical** to the reference (X/Y within 1 micrometre, S exact, bounding box).
* Rules found by black-box probing: the engine ignores Luban's pre-processed image and reads the original; the
  grid is `ceil(size_f32 / fillInterval)` (6.3 mm gives 46 columns because 6.3 is held as float32); upscaling is
  bilinear with corner-aligned mapping, downscaling is area averaging; `bw` burns when grey `< bwThreshold`;
  `greyscale` is serpentine error diffusion at grid resolution (no rounding, clamp 0..255, white when `>= 127.5`);
  grey conversion happens at source resolution and is not truncated (this matters for `Luster` only); rows run
  left-to-right on even grid rows and right-to-left on odd ones, empty rows are skipped, leading and trailing white
  is trimmed, inner white gaps are explicit `S0` moves.
* **Blindness:** the last 6 cases were written after the rules were fixed. 5 of 6 passed first time; the sixth
  exposed two bugs (the float32 grid size and the Luster order), so they are no longer blind either.
* **Not covered:** `halftone`, `greyscale-dot` movement (a different per-pixel `M3/G4/M5` format), vertical scan,
  brightness/contrast/whiteClip, alpha, flip/rotation, JPEG colour handling beyond decode.
* **Time estimate is not modelled.** A constant-speed model is off by up to 38% (20 cases); no simple linear model
  of path lengths and segment counts fits better than ~14%. The reference probably includes acceleration. Do not
  use it for anything but a rough hint until it is modelled from real machine behaviour.

## CNC vector, path mode (`src/cnc.rs`, `tests/cnc_oracle.rs`)

Follows the SVG outline at depth, in passes. `oracle/run_oracle_cnc.py <LunarTPP>` regenerates the 24 cases
(synthetic SVGs, standard 3.175 mm end mill, A350).

* **24/24 command-for-command identical** to the reference (X/Y/Z within 1 micrometre, feeds exact), bounding box
  exact (including Z), time estimate within 4.4% (0.7-4.2% on the last 8).
* Rules found: header is `G90 G21 G0 Z<stop> F<jog>`; subpaths in FILE order, entered at their first vertex (unlike
  the laser engine, which chains by distance); passes are the outer loop (all subpaths at depth 1, then depth 2, ...),
  depths are multiples of `stepDown`, the last clipped to `targetDepth`, a step larger than the depth gives one pass;
  each subpath: rapid to XY, rapid to the safety height (if not already there), `G1 Z-depth F<plunge>`, `G1 ... F<work>`,
  rapid up to the safety height; one `M3 P100` before the first plunge; `M5`, rapid to the stop height, rapid to
  X0 Y0. Words are modal (only changed axes and feeds are written). A closed subpath of two points still returns
  to its start. Z values are float32-truncated by the reference (-0.699 for -0.7).
* **Blindness:** the last 8 cases were a blind check: 6/8 passed first time; the two failures had one cause (the
  two-point closed subpath), so they are no longer blind.
* **Not covered here:** see the outline/pocket section below; tabs, rotary, relief/mesh carving, V-bit tools.
* **Time estimate:** empirical (`0.9925 x feed-time + 0.2037 s per rapid move`, assuming the machine starts at Z=0).

### CNC outline and pocket

* `outline` (tool-radius contour, outside): **10/10 cases identical**, including open paths, overlapping and nested shapes, and tool
  diameters 1.5-6 mm. The reference is Clipper 6 (`ClipperOffset`, round joins, arc tolerance 0.0025 mm): ring start, ring order
  and the arc chords (count = round(angle x steps per radian)) all match when the same algorithm runs
  (Rust port `solidmesh-clipper`, BSD-2). Output coordinates are truncated, not rounded, to 3 decimals (6.5875 -> 6.587).
* `pocket` / `fill` (identical in the reference): inset the union of the shapes by the tool radius (mitre joins), hatch with
  horizontal rows every `stepOver` at multiples of `stepOver` from the CANVAS BOTTOM, alternating direction by row number, every
  row interval and then every contour edge as its own plunge/cut/lift. Open subpaths are closed by a straight line. Holes are ignored (a
  nested inner shape does not change the pocket). Several shapes are inset one by one and unioned.
  **15/15 cases match**, with two documented deviations: row ends on slanted edges differ by up to 2 micrometres in one case
  (test tolerance 2.5 um for pockets), and the reference sometimes repeats an unchanged axis on the first contour move (the test
  compares modal state, so this counts as equal).
* **Blindness:** the last 10 outline/pocket cases (random regular polygons) were a blind check: 5/5 outlines and 4/5 pockets passed
  exactly first time (that pocket result was before the rows were computed from the untruncated ring; 2 of 5 failed before that fix).
  They are no longer blind.
* Still missing: tabs, V-bit tools, curve flattening parity (circle = 16-gon in the reference), pocket with holes (the reference ignores
  them), `anchor`, rotary and relief carving.
* Time (all CNC cases): `1.0017 x feed time + 0.1011 s per rapid + 0.6058 s`, max error 4.2% over 54 jobs.

## G-code text stage (`src/gcode.rs`, `tests/gcode_oracle.rs`)

Toolpath JSON to G-code text: line formatting, laser multi-pass, GRBL flavour and the file header. It is a port of Luban's own
`GcodeGenerator.js` and of the header block in `generateGcode.js`, so the reference is Luban's JavaScript, which
`oracle/gcode/gen.py <luban-repo> ` runs (node) on the toolpaths of the other 100 oracle files.

* **72/72 jobs byte-identical** (laser vector, raster, CNC; Marlin and GRBL; multi-pass 1 and 3; initial height offset; position offsets; with and
  without fixed power). A second test compares `toFixed(2)` and number printing with real JavaScript on 22 tricky values
  (ties like 0.125, `-0`, `1e-7`).
* JavaScript behaviours kept on purpose: X/Y/Z/B are printed with `toFixed(2)` (so the G-code has 0.01 mm resolution although the toolpath has
  0.001 mm); other words print as JS numbers; a comment is appended without a space.
* Not covered: several toolpaths in one file (Luban inserts extra `;Header Start` blocks), the 2 W laser standby lines, the crosshair
  `M2003/M2004` lines, thumbnail generation, and the machine-side upload. The header's last three lines (Luban version, date, empty line) are
  caller-supplied.
* Not a physical check: this proves the text equals what Luban would write for the same toolpath, not that a machine accepts it.

## Licence

AGPL-3.0-or-later. The reference outputs in `oracle/cases/*.expected.json` were produced by Snapmaker's
AGPL-licensed engine from our own inputs. Behaviour was derived by observation of those outputs, not from the
engine's source (which is not public).
