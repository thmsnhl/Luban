//! Proof of concept: turn an SVG into a Snapmaker-style laser *vector* toolpath.
//!
//! The output mirrors the JSON that Luban's reference engine (`LunarTPP`) writes, so the two can be
//! compared in tests (see `tests/oracle.rs`). Behaviour implemented here was derived from observed
//! reference output on our own test SVGs, not from the engine's source:
//!
//! * coordinates are millimetres, origin at the centre of the SVG canvas, Y up;
//! * subpaths are chained greedily, nearest first, beginning with the first subpath in the document, and the
//!   chain is emitted in reverse (observed behaviour; the reason for it is not known). Closed subpaths are
//!   entered at the vertex nearest to the previous one, open ones at their nearer end;
//! * `G0` travels to the first point, the first `G1` of a path carries `S` (laser power 0..255),
//!   later `G1` moves only list the axes that changed; closed paths return to their start point;
//! * the job ends with `G0 X0 Y0`, `M5 S0`; the reported bounding box includes the origin.
//!
//! Not implemented yet: fill mode, raster modes, multi-pass, rotation, path optimisation.

pub mod cnc;
pub mod design;
pub mod gcode;
pub mod raster;
use kurbo::{BezPath, PathEl, Point};
use serde_json::{json, Map, Value};

const EST_OVERHEAD_JOB_S: f64 = 0.061;
const EST_OVERHEAD_PATH_S: f64 = 0.045;

#[derive(Debug, Clone)]
pub struct LaserVectorSettings {
    /// Target size of the whole SVG canvas in millimetres (Luban's `transformation.width/height`).
    pub width_mm: f64,
    pub height_mm: f64,
    /// mm/min
    pub jog_speed: f64,
    /// mm/min
    pub work_speed: f64,
    /// 0..=100
    pub fixed_power_percent: f64,
    /// Offset added later by the G-code stage; passed through into the output.
    pub position_x: f64,
    pub position_y: f64,
    /// Maximum allowed deviation when flattening curves, in mm.
    pub tolerance_mm: f64,
}

impl Default for LaserVectorSettings {
    fn default() -> Self {
        Self {
            width_mm: 0.0,
            height_mm: 0.0,
            jog_speed: 3000.0,
            work_speed: 800.0,
            fixed_power_percent: 100.0,
            position_x: 0.0,
            position_y: 0.0,
            tolerance_mm: 0.0025,
        }
    }
}

#[derive(Debug)]
pub enum Error {
    Svg(String),
    Settings(&'static str),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Error::Svg(e) => write!(f, "cannot parse SVG: {e}"),
            Error::Settings(e) => write!(f, "invalid settings: {e}"),
        }
    }
}
impl std::error::Error for Error {}

/// One drawn subpath in output coordinates (mm, centred, Y up).
#[derive(Debug, Clone, PartialEq)]
pub struct Polyline {
    pub points: Vec<(f64, f64)>,
}

fn round3(v: f64) -> f64 {
    let r = (v * 1000.0).round() / 1000.0;
    if r == 0.0 { 0.0 } else { r } // avoid -0.0
}

fn collect_paths(group: &usvg::Group, out: &mut Vec<BezPath>) {
    for node in group.children() {
        match node {
            usvg::Node::Group(g) => collect_paths(g, out),
            usvg::Node::Path(p) => {
                let Some(data) = p.data().clone().transform(p.abs_transform()) else { continue };
                let mut bez = BezPath::new();
                for seg in data.segments() {
                    use usvg::tiny_skia_path::PathSegment as S;
                    let pt = |p: usvg::tiny_skia_path::Point| Point::new(p.x as f64, p.y as f64);
                    match seg {
                        S::MoveTo(a) => bez.move_to(pt(a)),
                        S::LineTo(a) => bez.line_to(pt(a)),
                        S::QuadTo(a, b) => bez.quad_to(pt(a), pt(b)),
                        S::CubicTo(a, b, c) => bez.curve_to(pt(a), pt(b), pt(c)),
                        S::Close => bez.close_path(),
                    }
                }
                out.push(bez);
            }
            // Images and text are out of scope for the vector PoC.
            _ => {}
        }
    }
}

/// Flatten an SVG into subpaths in output coordinates, in document order. The flag says whether the subpath is
/// closed (the duplicate closing vertex is dropped).
pub fn raw_subpaths(svg: &str, s: &LaserVectorSettings) -> Result<Vec<(Vec<(f64, f64)>, bool)>, Error> {
    if !(s.width_mm > 0.0 && s.height_mm > 0.0) {
        return Err(Error::Settings("width_mm and height_mm must be positive"));
    }
    let tree = usvg::Tree::from_str(svg, &usvg::Options::default()).map_err(|e| Error::Svg(e.to_string()))?;
    let size = tree.size();
    let (w_px, h_px) = (size.width() as f64, size.height() as f64);
    let scale_x = s.width_mm / w_px;
    let scale_y = s.height_mm / h_px;

    let mut paths = Vec::new();
    collect_paths(tree.root(), &mut paths);

    let to_out = |p: Point| (round3((p.x - w_px / 2.0) * scale_x), round3((h_px / 2.0 - p.y) * scale_y));
    let tol_px = s.tolerance_mm / scale_x.max(scale_y);

    // 1. Flatten every subpath, in document order. Closed subpaths drop their duplicate closing vertex.
    let mut raw: Vec<(Vec<(f64, f64)>, bool)> = Vec::new();
    for bez in paths.iter() {
        let mut current: Vec<Point> = Vec::new();
        let mut closed = false;
        let flush = |cur: &mut Vec<Point>, closed: &mut bool, raw: &mut Vec<(Vec<(f64, f64)>, bool)>| {
            if cur.len() >= 2 {
                let mut pts: Vec<(f64, f64)> = cur.iter().map(|p| to_out(*p)).collect();
                pts.dedup();
                if *closed && pts.first() == pts.last() { pts.pop(); }
                if pts.len() >= 2 { raw.push((pts, *closed)); }
            }
            cur.clear();
            *closed = false;
        };
        kurbo::flatten(bez.elements().iter().copied(), tol_px, |el| match el {
            PathEl::MoveTo(p) => {
                flush(&mut current, &mut closed, &mut raw);
                current.push(p);
            }
            PathEl::LineTo(p) => current.push(p),
            PathEl::ClosePath => closed = true,
            _ => unreachable!("flatten emits only lines"),
        });
        flush(&mut current, &mut closed, &mut raw);
    }

    Ok(raw)
}

/// Flatten an SVG into polylines in output coordinates, in the reference engine's order.
pub fn polylines(svg: &str, s: &LaserVectorSettings) -> Result<Vec<Polyline>, Error> {
    // The laser path treats a two-point closed subpath as open (not verified against the reference).
    let raw: Vec<_> = raw_subpaths(svg, s)?.into_iter().map(|(p, c)| { let c = c && p.len() >= 3; (p, c) }).collect();
    // 2. Order them like the reference engine: a greedy nearest-neighbour chain that starts with the first
    //    subpath (at its first vertex). The next subpath is the one with a vertex nearest to the current
    //    position; a closed subpath is entered at that vertex, an open one at whichever end is nearer
    //    (and is then drawn from that end). The finished chain is emitted in reverse.
    let mut result: Vec<Polyline> = Vec::with_capacity(raw.len());
    let mut remaining: Vec<(Vec<(f64, f64)>, bool)> = raw;
    let mut cur: Option<(f64, f64)> = None;
    while !remaining.is_empty() {
        // (path index, entry vertex index, reverse direction?)
        let (idx, vertex, reversed) = match cur {
            None => (0, 0, false),
            Some(c) => {
                let mut best = (0usize, 0usize, false, f64::MAX);
                for (i, (pts, closed)) in remaining.iter().enumerate() {
                    if *closed {
                        for (k, p) in pts.iter().enumerate() {
                            let d = dist(c, *p);
                            if d < best.3 { best = (i, k, false, d); }
                        }
                    } else {
                        let d_first = dist(c, pts[0]);
                        let d_last = dist(c, pts[pts.len() - 1]);
                        if d_first < best.3 { best = (i, 0, false, d_first); }
                        if d_last < best.3 { best = (i, 0, true, d_last); }
                    }
                }
                (best.0, best.1, best.2)
            }
        };
        let (mut pts, closed) = remaining.remove(idx);
        if closed {
            pts.rotate_left(vertex);
            pts.push(pts[0]);
        } else if reversed {
            pts.reverse();
        }
        cur = pts.last().copied();
        result.push(Polyline { points: pts });
    }
    result.reverse();
    Ok(result)
}

fn dist(a: (f64, f64), b: (f64, f64)) -> f64 {
    ((a.0 - b.0).powi(2) + (a.1 - b.1).powi(2)).sqrt()
}

/// Build the full toolpath JSON (same shape as the reference engine's output).
pub fn laser_vector_toolpath(svg: &str, s: &LaserVectorSettings) -> Result<Value, Error> {
    let lines = polylines(svg, s)?;
    let power = (s.fixed_power_percent.clamp(0.0, 100.0) / 100.0 * 255.0).floor();

    let mut data: Vec<Value> = vec![
        json!({"C": "; G-code for laser engraving"}),
        json!({"C": "; Generated by luban-toolpath-poc"}),
        json!({"C": "; G-code START <<<"}),
        json!({"G": 90}),
        json!({"G": 21}),
        // Machine set-up lines copied verbatim from reference output for the A350 10W laser.
        // Their meaning is not yet confirmed (see docs): do not change without hardware verification.
        json!({"M": 2000, "W": 1.0, "P": 100.0}),
        json!({"M": 2000, "W": 2.0, "P": 100.0}),
        json!({"M": 4, "S": 0.0}),
        json!({"M": 9}),
        json!({"M": 2000, "L": 23.0, "P": 1.0}),
        json!({"G": 0, "F": s.jog_speed}),
        json!({"G": 1, "F": s.work_speed}),
    ];

    // The reference's bounding box includes the origin (the job starts and ends there).
    let (mut min, mut max) = ((0.0f64, 0.0f64), (0.0f64, 0.0f64));
    let (mut cut_len, mut jog_len) = (0.0, 0.0);
    let mut pos = (0.0, 0.0);
    for line in &lines {
        let start = line.points[0];
        jog_len += dist(pos, start);
        data.push(json!({"G": 0, "X": start.0, "Y": start.1}));
        pos = start;
        for (i, p) in line.points.iter().enumerate() {
            min = (min.0.min(p.0), min.1.min(p.1));
            max = (max.0.max(p.0), max.1.max(p.1));
            if i == 0 { continue; }
            let mut cmd = Map::new();
            cmd.insert("G".into(), json!(1));
            if p.0 != pos.0 { cmd.insert("X".into(), json!(p.0)); }
            if p.1 != pos.1 { cmd.insert("Y".into(), json!(p.1)); }
            if i == 1 { cmd.insert("S".into(), json!(power)); }
            cut_len += dist(pos, *p);
            pos = *p;
            data.push(Value::Object(cmd));
        }
    }
    jog_len += dist(pos, (0.0, 0.0));
    data.push(json!({"G": 0, "X": 0.0, "Y": 0.0}));
    data.push(json!({"M": 5, "S": 0.0}));
    data.push(json!({"C": "; G-code END <<<"}));

    // Constant-speed model plus an empirical per-job and per-subpath overhead. The constants were fitted to
    // the reference engine's estimates on 26 test jobs (max residual about 0.05 s); their physical cause
    // (acceleration, laser switching) is unknown, so treat them as calibration, not as machine truth.
    let estimated = cut_len / (s.work_speed / 60.0) + jog_len / (s.jog_speed / 60.0)
        + if lines.is_empty() { 0.0 } else { EST_OVERHEAD_JOB_S + EST_OVERHEAD_PATH_S * (lines.len() as f64 - 1.0) };

    Ok(json!({
        "from": "luban-toolpath-poc",
        "headType": "laser",
        "mode": "vector",
        "movementMode": "greyscale-line",
        "estimatedTime": (estimated * 1000.0).round() / 1000.0,
        "isRotate": false,
        "diameter": 0.0,
        "positionX": s.position_x,
        "rotationB": 0.0,
        "positionY": s.position_y,
        "positionZ": 0.0,
        "boundingBox": {
            "min": {"x": min.0, "y": min.1, "z": 0, "b": 0},
            "max": {"x": max.0, "y": max.1, "z": 0, "b": 0}
        },
        "data": data
    }))
}

/// Size of an SVG in millimetres, from its own width/height (CSS pixels at 96 per inch, as usvg reads them).
pub fn svg_size_mm(svg: &str) -> Result<(f64, f64), Error> {
    let tree = usvg::Tree::from_str(svg, &usvg::Options::default()).map_err(|e| Error::Svg(e.to_string()))?;
    let s = tree.size();
    Ok((s.width() as f64 * 25.4 / 96.0, s.height() as f64 * 25.4 / 96.0))
}

#[cfg(test)]
mod size_tests {
    #[test]
    fn size_in_mm() {
        let (w, h) = super::svg_size_mm("<svg xmlns='http://www.w3.org/2000/svg' width='100mm' height='50mm'/>").unwrap();
        assert!((w - 100.0).abs() < 0.01 && (h - 50.0).abs() < 0.01, "{w} {h}");
        let (w, _) = super::svg_size_mm("<svg xmlns='http://www.w3.org/2000/svg' width='96' height='96'/>").unwrap();
        assert!((w - 25.4).abs() < 0.001);
    }
}
