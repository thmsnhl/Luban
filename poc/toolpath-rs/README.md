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

## Licence

AGPL-3.0-or-later. The reference outputs in `oracle/cases/*.expected.json` were produced by Snapmaker's
AGPL-licensed engine from our own inputs. Behaviour was derived by observation of those outputs, not from the
engine's source (which is not public).
