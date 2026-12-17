//! CNC vector toolpaths (path following, multi-pass in depth).
//!
//! Rules reverse-engineered from the reference engine's output on our own SVG files (see
//! `oracle/run_oracle_cnc.py`). Scope: `pathType: "path"` only, no tabs, no tool offset. `outline`, `pocket` and
//! `fill` are NOT implemented yet (the reference rounds outline corners in 14 chords per quarter turn).
use crate::{raw_subpaths, Error, LaserVectorSettings};
use serde_json::{json, Map, Value};

#[derive(Clone, Debug)]
pub struct CncPathSettings {
    pub width_mm: f64,
    pub height_mm: f64,
    pub target_depth: f64,
    pub step_down: f64,
    pub safety_height: f64,
    pub stop_height: f64,
    pub jog_speed: f64,
    pub work_speed: f64,
    pub plunge_speed: f64,
    pub path_type: PathType,
    pub tool_diameter: f64,
    pub step_over: f64,
    /// Travel direction of Outline/Inside rings. `Native` keeps the reference engine's order (used by the oracle tests).
    pub direction: Direction,
    /// Holding tabs for Path/Outline/Inside. `count: 0` means none.
    pub tabs: Tabs,
    /// Pocket only: leave holes and islands standing (needs nesting-aware offsets). The reference engine ignores them,
    /// so this is off by default and the oracle tests run without it.
    pub islands: bool,
    /// Spindle power in percent (`M3 P..`); 100 is what the reference writes.
    pub spindle_percent: f64,
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum PathType { Path, Outline, Inside, Pocket }
/// Climb: the workpiece wall being cut lies to the LEFT of the travel direction (clockwise spindle, M3);
/// conventional: to the right.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Direction { Native, Climb, Conventional }
/// `count` bridges per path, each `width` mm long along the path, left standing `height` mm above the final depth.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Tabs { pub count: usize, pub width: f64, pub height: f64 }
impl Default for Tabs { fn default() -> Self { Self { count: 0, width: 4.0, height: 1.0 } } }
impl Default for CncPathSettings {
    fn default() -> Self {
        Self { width_mm: 0.0, height_mm: 0.0, target_depth: 2.0, step_down: 0.5, safety_height: 1.0, stop_height: 80.0,
            jog_speed: 1500.0, work_speed: 300.0, plunge_speed: 300.0, path_type: PathType::Path, tool_diameter: 3.175, step_over: 0.25,
            direction: Direction::Native, tabs: Tabs::default(), islands: false, spindle_percent: 100.0 }
    }
}

/// Depths of the successive passes (positive numbers): multiples of `step_down`, the last one clipped to the target.
pub fn pass_depths(target: f64, step: f64) -> Vec<f64> {
    let mut v = vec![];
    if target <= 0.0 || step <= 0.0 { return v; }
    let mut k = 1.0;
    while step * k < target - 1e-9 { v.push(step * k); k += 1.0; }
    v.push(target);
    v
}

/// Emits only the words that changed, like the reference's modal output.
struct Out { data: Vec<Value>, x: f64, y: f64, z: f64, f: Option<f64> }
impl Out {
    fn mv(&mut self, g: u8, x: Option<f64>, y: Option<f64>, z: Option<f64>, f: Option<f64>) {
        let mut c = Map::new();
        c.insert("G".into(), json!(g));
        if let Some(x) = x { if x != self.x { c.insert("X".into(), json!(x)); self.x = x; } }
        if let Some(y) = y { if y != self.y { c.insert("Y".into(), json!(y)); self.y = y; } }
        if let Some(z) = z { if z != self.z { c.insert("Z".into(), json!(z)); self.z = z; } }
        if let Some(f) = f { if self.f != Some(f) { c.insert("F".into(), json!(f)); self.f = Some(f); } }
        if c.len() > 1 { self.data.push(Value::Object(c)); }
    }
}

pub fn cnc_path_toolpath(svg: &str, s: &CncPathSettings) -> Result<Value, Error> {
    let v = LaserVectorSettings { width_mm: s.width_mm, height_mm: s.height_mm, ..Default::default() };
    let mut subpaths = raw_subpaths(svg, &v)?; // file order, entered at the first vertex
    let mut contour_from = usize::MAX;
    match s.path_type {
        PathType::Outline => subpaths = outline_rings(&subpaths, s.tool_diameter / 2.0),
        PathType::Pocket => {
            let (p, c) = if s.islands { pocket_with_islands(&subpaths, s.tool_diameter / 2.0, s.step_over, s.height_mm) } else { pocket_paths(&subpaths, s.tool_diameter / 2.0, s.step_over, s.height_mm) };
            subpaths = p; contour_from = c;
        }
        PathType::Inside => subpaths = inside_rings(&subpaths, s.tool_diameter / 2.0),
        PathType::Path => {}
    }
    if matches!(s.path_type, PathType::Outline | PathType::Inside) && s.direction != Direction::Native {
        subpaths = apply_direction(subpaths, s.path_type == PathType::Inside, s.direction == Direction::Climb);
    }
    let tabs_on = s.tabs.count > 0 && s.tabs.width > 0.0 && s.tabs.height > 0.0 && s.path_type != PathType::Pocket;
    let tab_top = s.target_depth - s.tabs.height; // tabs stand from the floor up to this depth
    let mut o = Out { data: vec![], x: 0.0, y: 0.0, z: s.stop_height, f: None };
    o.data.extend([json!({"C": "; G-code for laser engraving"}), json!({"C": "; Generated by luban-toolpath-poc"}),
        json!({"C": "; G-code START <<<"}), json!({"G": 90}), json!({"G": 21})]);
    // The first Z move always carries the jog feed; Z is "unknown" until then, so force the word.
    o.data.push(json!({"G": 0, "Z": s.stop_height, "F": s.jog_speed})); o.f = Some(s.jog_speed);
    let (mut min, mut max) = ((0.0f64, 0.0f64), (0.0f64, 0.0f64));
    let mut min_z = 0.0f64;
    let (mut cut, mut jog, mut plunge) = (0.0f64, 0.0f64, 0.0f64);
    let mut first = true;
    let mut pos = (0.0f64, 0.0f64);
    for d in pass_depths(s.target_depth, s.step_down) {
        for (idx, (pts, closed)) in subpaths.iter().enumerate() {
            // The reference writes both axes of the first contour move even when one is unchanged.
            if idx == contour_from { o.x = f64::NAN; o.y = f64::NAN; }
            let mut line = pts.clone();
            if *closed { line.push(line[0]); }
            jog += ((line[0].0 - pos.0).powi(2) + (line[0].1 - pos.1).powi(2)).sqrt();
            o.mv(0, Some(line[0].0), Some(line[0].1), None, None);
            o.mv(0, None, None, Some(s.safety_height), None);
            if first { o.data.push(json!({"M": 3, "P": s.spindle_percent})); first = false; }
            o.mv(1, None, None, Some(-d), Some(s.plunge_speed));
            plunge += s.safety_height + d; min_z = min_z.min(-d);
            let mut prev = line[0];
            if tabs_on && d > tab_top + 1e-9 && tab_top > 0.0 {
                // below the tab top: lift over each tab, cut down again after it
                let mut lifted = false;
                for (p, in_tab) in tab_points(&line, &s.tabs) {
                    if in_tab != lifted { o.mv(1, None, None, Some(if in_tab { -tab_top } else { -d }), Some(s.plunge_speed)); lifted = in_tab; }
                    o.mv(1, Some(p.0), Some(p.1), None, Some(s.work_speed));
                    cut += ((p.0 - prev.0).powi(2) + (p.1 - prev.1).powi(2)).sqrt(); prev = p;
                }
                if lifted { o.mv(1, None, None, Some(-d), Some(s.plunge_speed)); }
            } else {
                for p in &line[1..] {
                    o.mv(1, Some(p.0), Some(p.1), None, Some(s.work_speed));
                    cut += ((p.0 - prev.0).powi(2) + (p.1 - prev.1).powi(2)).sqrt(); prev = *p;
                }
            }
            for p in &line { min = (min.0.min(p.0), min.1.min(p.1)); max = (max.0.max(p.0), max.1.max(p.1)); }
            pos = prev;
            o.mv(0, None, None, Some(s.safety_height), None);
        }
    }
    o.data.push(json!({"M": 5}));
    o.mv(0, None, None, Some(s.stop_height), None);
    o.mv(0, Some(0.0), Some(0.0), None, None);
    // Time: every move at its feed (the machine is assumed to start at Z=0, so the first lift to the stop height
    // counts), plus 0.1011 s per rapid move and 0.6058 s per job. Empirical fit on 44 jobs, max error 4.2%; the physical
    // cause (acceleration, tool-change pauses?) is unknown.
    let (mut p, mut f, mut raw, mut n_rapid) = ([0.0f64; 3], s.jog_speed, 0.0f64, 0usize);
    for c in o.data.iter().filter_map(|c| c.as_object()) {
        let Some(g) = c.get("G").and_then(|g| g.as_u64()) else { continue };
        if let Some(nf) = c.get("F").and_then(|v| v.as_f64()) { f = nf; }
        let q = [c.get("X").and_then(|v| v.as_f64()).unwrap_or(p[0]), c.get("Y").and_then(|v| v.as_f64()).unwrap_or(p[1]), c.get("Z").and_then(|v| v.as_f64()).unwrap_or(p[2])];
        let d = ((q[0] - p[0]).powi(2) + (q[1] - p[1]).powi(2) + (q[2] - p[2]).powi(2)).sqrt();
        if g == 1 { raw += d / (f / 60.0); } else { raw += d / (s.jog_speed / 60.0); n_rapid += 1; }
        p = q;
    }
    let _ = (cut, jog, plunge);
    let est = 1.0017 * raw + 0.1011 * n_rapid as f64 + 0.6058;
    Ok(json!({"from": "luban-toolpath-poc", "headType": "cnc", "mode": "vector", "estimatedTime": (est * 1000.0).round() / 1000.0,
        "boundingBox": {"min": {"x": min.0, "y": min.1, "z": min_z, "b": 0}, "max": {"x": max.0, "y": max.1, "z": s.stop_height, "b": 0}},
        "data": o.data}))
}

/// Tool-radius outline: every subpath is grown outward by the tool radius with round joins, exactly like Clipper 6
/// (integer coordinates at 1000 units per mm, arc tolerance 0.0025 mm). The reference engine's output matches this
/// library's ring order, start vertex and arc discretisation (chord count = round(angle * steps per radian)).
pub fn outline_rings(subpaths: &[(Vec<(f64, f64)>, bool)], radius: f64) -> Vec<(Vec<(f64, f64)>, bool)> {
    use solidmesh_clipper::clipper6::{types::ip, ClipperOffset, EndType, JoinType};
    const SCALE: f64 = 100000.0;
    let mut co = ClipperOffset::new(2.0, 0.0025 * SCALE);
    for (pts, closed) in subpaths {
        let path: Vec<_> = pts.iter().map(|p| ip((p.0 * SCALE).round() as i64, (p.1 * SCALE).round() as i64)).collect();
        co.add_path(&path, JoinType::Round, if *closed { EndType::ClosedPolygon } else { EndType::OpenRound });
    }
    let mut sol = Vec::new();
    co.execute(&mut sol, radius * SCALE).expect("offset");
    sol.into_iter().filter(|r| r.len() >= 3).map(|r| (r.iter().map(|p| (trunc3(p.x as f64 / SCALE), trunc3(p.y as f64 / SCALE))).collect(), true)).collect()
}

fn signed_area(r: &[(f64, f64)]) -> f64 {
    (0..r.len()).map(|i| { let (a, b) = (r[i], r[(i + 1) % r.len()]); a.0 * b.1 - b.0 * a.1 }).sum::<f64>() / 2.0
}
fn point_in_ring(p: (f64, f64), ring: &[(f64, f64)]) -> bool {
    let mut c = false;
    for i in 0..ring.len() {
        let (a, b) = (ring[i], ring[(i + 1) % ring.len()]);
        if (a.1 > p.1) != (b.1 > p.1) && p.0 < (b.0 - a.0) * (p.1 - a.1) / (b.1 - a.1) + a.0 { c = !c; }
    }
    c
}
/// How many of the other closed rings contain each ring (its first vertex): even = outer boundary, odd = hole.
pub fn nesting_depths(rings: &[Vec<(f64, f64)>]) -> Vec<usize> {
    (0..rings.len()).map(|i| (0..rings.len()).filter(|&j| j != i && point_in_ring(rings[i][0], &rings[j])).count()).collect()
}
fn reversed_keep_start(r: &[(f64, f64)]) -> Vec<(f64, f64)> {
    let mut v = vec![r[0]]; v.extend(r[1..].iter().rev()); v
}

/// Set the travel direction of every closed ring (see [`Direction`]). The workpiece wall lies INSIDE an outside-cut
/// ring and OUTSIDE an inside-cut ring; for a hole (odd nesting depth) it is the other way round. Climb wants the
/// wall on the left of the travel: counter-clockwise when the wall is inside the ring, clockwise when it is outside.
/// The start vertex is kept.
pub fn apply_direction(rings: Vec<(Vec<(f64, f64)>, bool)>, inside_cut: bool, climb: bool) -> Vec<(Vec<(f64, f64)>, bool)> {
    let closed: Vec<Vec<(f64, f64)>> = rings.iter().map(|(p, c)| if *c { p.clone() } else { vec![(f64::NAN, f64::NAN)] }).collect();
    let depth = nesting_depths(&closed);
    rings.into_iter().enumerate().map(|(i, (pts, c))| {
        if !c || pts.len() < 3 { return (pts, c); }
        let hole = depth[i] % 2 == 1;
        let wall_inside_ring = inside_cut == hole; // outside cut, outer ring: wall inside; inside cut, outer ring: wall outside
        let want_ccw = climb == wall_inside_ring;
        let is_ccw = signed_area(&pts) > 0.0;
        if is_ccw == want_ccw { (pts, c) } else { (reversed_keep_start(&pts), c) }
    }).collect()
}

/// Walk a polyline and mark which stretches belong to a tab. `count` tabs of `width` mm are spread evenly by length
/// (centred in equal slots, so neither end of the path is inside a tab); fewer are used when the path is too short
/// for them. Returns the points to travel to, each with "the move TO this point is inside a tab".
pub fn tab_points(line: &[(f64, f64)], t: &Tabs) -> Vec<((f64, f64), bool)> {
    let seg_len = |i: usize| ((line[i + 1].0 - line[i].0).powi(2) + (line[i + 1].1 - line[i].1).powi(2)).sqrt();
    let total: f64 = (0..line.len() - 1).map(seg_len).sum();
    let n = t.count.min((total / (t.width * 3.0)).floor() as usize);
    if n == 0 { return line[1..].iter().map(|p| (*p, false)).collect(); }
    let slot = total / n as f64;
    let intervals: Vec<(f64, f64)> = (0..n).map(|i| { let c = (i as f64 + 0.5) * slot; (c - t.width / 2.0, c + t.width / 2.0) }).collect();
    // cut points along the path (arc length), sorted: every interval start and end
    let mut cuts: Vec<f64> = intervals.iter().flat_map(|&(a, b)| [a, b]).collect();
    cuts.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let in_tab = |mid: f64| intervals.iter().any(|&(a, b)| mid > a && mid < b);
    let mut out = vec![]; let mut s0 = 0.0;
    for i in 0..line.len() - 1 {
        let l = seg_len(i); let s1 = s0 + l;
        let mut marks: Vec<f64> = cuts.iter().cloned().filter(|&c| c > s0 + 1e-9 && c < s1 - 1e-9).collect();
        marks.push(s1);
        let mut from = s0;
        for m in marks {
            let f = if l > 0.0 { (m - s0) / l } else { 1.0 };
            let pt = if m == s1 { line[i + 1] } else { (line[i].0 + (line[i + 1].0 - line[i].0) * f, line[i].1 + (line[i + 1].1 - line[i].1) * f) };
            out.push((pt, in_tab((from + m) / 2.0)));
            from = m;
        }
        s0 = s1;
    }
    out
}

/// Tool path for cutting INSIDE the shapes: the region (outer boundaries minus holes, told apart by nesting depth) is
/// shrunk by the tool radius (Clipper 6, round joins, so concave corners become arcs as the real tool would leave
/// them): outer boundaries move inwards, hole boundaries outwards. Open paths have no inside and are skipped. A
/// shape narrower than the tool yields no ring. NOT compared with the reference engine, which has no such mode;
/// checked by geometry in `tests/cnc_inside.rs` instead.
pub fn inside_rings(subpaths: &[(Vec<(f64, f64)>, bool)], radius: f64) -> Vec<(Vec<(f64, f64)>, bool)> {
    use solidmesh_clipper::clipper6::{types::ip, ClipperOffset, EndType, JoinType};
    const SCALE: f64 = 100000.0;
    let rings: Vec<Vec<(f64, f64)>> = subpaths.iter().filter(|(p, c)| *c && p.len() >= 3).map(|(p, _)| p.clone()).collect();
    let depth = nesting_depths(&rings);
    let mut co = ClipperOffset::new(2.0, 0.0025 * SCALE);
    for (r, d) in rings.iter().zip(depth) {
        let r = if (signed_area(r) > 0.0) == (d % 2 == 0) { r.clone() } else { reversed_keep_start(r) }; // outers CCW, holes CW
        let path: Vec<_> = r.iter().map(|p| ip((p.0 * SCALE).round() as i64, (p.1 * SCALE).round() as i64)).collect();
        co.add_path(&path, JoinType::Round, EndType::ClosedPolygon);
    }
    let mut sol = Vec::new();
    co.execute(&mut sol, -radius * SCALE).expect("offset");
    sol.into_iter().filter(|r| r.len() >= 3).map(|r| (r.iter().map(|p| (trunc3(p.x as f64 / SCALE), trunc3(p.y as f64 / SCALE))).collect::<Vec<_>>(), true)).collect()
}

/// Pocket: inset the union of the closed subpaths by the tool radius (Clipper 6, mitre joins), then hatch it with
/// horizontal rows every `step_over` mm and finish with the inset contour, one edge at a time. Every row interval and
/// every contour edge is its own plunge/cut/lift. Rows lie at multiples of `step_over` measured from the BOTTOM OF
/// THE CANVAS, run left-to-right on even row numbers and right-to-left on odd ones (counted from the first row).
pub fn pocket_paths(subpaths: &[(Vec<(f64, f64)>, bool)], radius: f64, step_over: f64, canvas_h: f64) -> (Vec<(Vec<(f64, f64)>, bool)>, usize) {
    use solidmesh_clipper::clipper6::{types::ip, ClipperOffset, EndType, JoinType};
    const SCALE: f64 = 100000.0;
    // Inset every closed subpath on its own, then take the union (Clipper 6 cannot inset overlapping or nested
    // polygons in one go: it mistakes the second one for a hole). A single subpath keeps Clipper 6's own ring.
    use solidmesh_clipper::{FillRule, PolygonsExtensions};
    let mut sol: Vec<Vec<solidmesh_clipper::Point64>> = Vec::new();
    let mut n_shapes = 0;
    for (pts, closed) in subpaths {
        // An open subpath is treated as if it were closed by a straight line back to its start.
        if !*closed && pts.len() < 3 { continue; }
        let mut co = ClipperOffset::new(2.0, 0.0025 * SCALE);
        let path: Vec<_> = pts.iter().map(|p| ip((p.0 * SCALE).round() as i64, (p.1 * SCALE).round() as i64)).collect();
        co.add_path(&path, JoinType::Miter, EndType::ClosedPolygon);
        let mut one = Vec::new();
        co.execute(&mut one, -radius * SCALE).expect("offset");
        sol.extend(one); n_shapes += 1;
    }
    if n_shapes > 1 { sol = sol.union(&Vec::new(), FillRule::NonZero).expect("union"); }
    let rings: Vec<Vec<(f64, f64)>> = sol.into_iter().filter(|r| r.len() >= 3).map(|r| r.iter().map(|p| (p.x as f64 / SCALE, p.y as f64 / SCALE)).collect()).collect();
    pocket_from_rings(&rings, step_over, canvas_h)
}

/// Pocket that leaves holes and islands standing: the region (outer boundaries minus holes, told apart by nesting
/// depth) is shrunk by the tool radius like in [`inside_rings`], so hole boundaries move outwards, then hatched and
/// finished with the contour exactly like the reference pocket.
pub fn pocket_with_islands(subpaths: &[(Vec<(f64, f64)>, bool)], radius: f64, step_over: f64, canvas_h: f64) -> (Vec<(Vec<(f64, f64)>, bool)>, usize) {
    let rings: Vec<Vec<(f64, f64)>> = inside_rings(subpaths, radius).into_iter().map(|(r, _)| r).collect();
    pocket_from_rings(&rings, step_over, canvas_h)
}

/// Rows (even-odd across all rings) and then the contour of every ring.
fn pocket_from_rings(rings: &[Vec<(f64, f64)>], step_over: f64, canvas_h: f64) -> (Vec<(Vec<(f64, f64)>, bool)>, usize) {
    let mut out = vec![];
    if rings.is_empty() { return (out, usize::MAX); }
    let (mut ymin, mut ymax) = (f64::MAX, f64::MIN);
    for r in rings { for p in r { ymin = ymin.min(p.1); ymax = ymax.max(p.1); } }
    let y0 = -canvas_h / 2.0;
    let mut k = ((ymin - y0) / step_over).ceil();
    let mut row = 0usize;
    while y0 + k * step_over <= ymax + 1e-9 {
        let y = y0 + k * step_over;
        let mut xs: Vec<f64> = vec![];
        for r in rings {
            for i in 0..r.len() {
                let (a, b) = (r[i], r[(i + 1) % r.len()]);
                if (a.1 <= y && y < b.1) || (b.1 <= y && y < a.1) { xs.push(a.0 + (y - a.1) / (b.1 - a.1) * (b.0 - a.0)); }
            }
        }
        xs.sort_by(|a, b| a.partial_cmp(b).unwrap());
        let mut iv: Vec<(f64, f64)> = xs.chunks(2).filter(|c| c.len() == 2).map(|c| (c[0], c[1])).collect();
        if row % 2 == 1 { iv.reverse(); }
        for (a, b) in iv {
            let (a, b) = if row % 2 == 1 { (b, a) } else { (a, b) };
            out.push((vec![(trunc3(a), trunc3(y)), (trunc3(b), trunc3(y))], false));
        }
        row += 1; k += 1.0;
    }
    let contour_from = out.len();
    // Empirical: the reference lists the inset rings in the opposite order to Clipper's result.
    for r in rings.iter().rev() {
        for i in 0..r.len() { let (a, b) = (r[i], r[(i + 1) % r.len()]);
            out.push((vec![(trunc3(a.0), trunc3(a.1)), (trunc3(b.0), trunc3(b.1))], false)); }
    }
    (out, contour_from)
}
/// The reference prints coordinates truncated (not rounded) to 3 decimals: 6.5875 -> 6.587, 3.4125 -> 3.412.
fn trunc3(v: f64) -> f64 { ((v.abs() * 1000.0 + 1e-6).floor() / 1000.0).copysign(v) }
