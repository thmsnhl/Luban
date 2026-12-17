//! An editable design: shapes as sets of rings (even-odd, so holes are just rings nested inside rings), boolean
//! operations (union, subtract, intersect, xor on Clipper 6 integers), primitives, transforms, an undo history and
//! an SVG writer. Coordinates are the ones the toolpath code uses: millimetres, centred, Y up.
use crate::{raw_subpaths, svg_size_mm, Error, LaserVectorSettings};
use solidmesh_clipper::clipper6::{types::ip, ClipType, Clipper, PolyFillType, PolyType};

pub type Pt = (f64, f64);

/// Integer grid of the boolean operations: 100 000 units per mm.
const SCALE: f64 = 100_000.0;
/// Rings smaller than this (mm²) are slivers left over from nearly touching shapes and are dropped.
pub const MIN_AREA: f64 = 0.01;
/// Largest distance (mm) between a circle and the polygon that stands for it.
pub const CURVE_TOLERANCE: f64 = 0.01;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Op { Union, Subtract, Intersect, Xor }

/// A shape: closed rings that together form an area (even-odd: a ring inside a ring is a hole), or one open path.
#[derive(Clone, Debug, PartialEq)]
pub struct Shape { pub rings: Vec<Vec<Pt>>, pub closed: bool, /// Laser layer 0..=2 (own power, speed and passes); kept by moves and by operations (the first picked shape decides).
    pub layer: u8 }

#[derive(Clone, Debug, PartialEq)]
pub struct Design { pub size: Pt, pub shapes: Vec<Shape> }

/// What an operation did besides the obvious.
#[derive(Debug, Default, PartialEq)]
pub struct Report { pub slivers_dropped: usize, pub result_shapes: usize }

pub fn ring_area(r: &[Pt]) -> f64 {
    (0..r.len()).map(|i| { let (a, b) = (r[i], r[(i + 1) % r.len()]); a.0 * b.1 - b.0 * a.1 }).sum::<f64>() / 2.0
}

/// How many other rings enclose each ring.
fn nesting_depths(rings: &[Vec<Pt>]) -> Vec<usize> {
    (0..rings.len()).map(|i| (0..rings.len()).filter(|&j| j != i && ring_in_ring(&rings[i], &rings[j])).count()).collect()
}
fn edge_distance(ring: &[Pt], p: Pt) -> f64 {
    (0..ring.len()).map(|i| {
        let (a, b) = (ring[i], ring[(i + 1) % ring.len()]);
        let (dx, dy) = (b.0 - a.0, b.1 - a.1);
        let l2 = dx * dx + dy * dy;
        let t = if l2 == 0.0 { 0.0 } else { (((p.0 - a.0) * dx + (p.1 - a.1) * dy) / l2).clamp(0.0, 1.0) };
        (p.0 - (a.0 + t * dx)).hypot(p.1 - (a.1 + t * dy))
    }).fold(f64::MAX, f64::min)
}
/// A ring lies inside another when none of its corners is clearly outside it and at least one is clearly inside.
/// Corners on the edge (within 1 µm) count as neither: the two halves of an xor touch like that, and a partly
/// overlapping neighbour has corners clearly outside, so it is not "inside" however many corners are.
fn ring_in_ring(inner: &[Pt], outer: &[Pt]) -> bool {
    let (mut inside, mut outside) = (0, 0);
    for &p in inner {
        if edge_distance(outer, p) < 1e-3 { continue; }
        if contains(outer, p) { inside += 1 } else { outside += 1 }
    }
    outside == 0 && inside > 0
}
fn contains(ring: &[Pt], p: Pt) -> bool {
    let mut c = false;
    for i in 0..ring.len() {
        let (a, b) = (ring[i], ring[(i + 1) % ring.len()]);
        if (a.1 > p.1) != (b.1 > p.1) && p.0 < (b.0 - a.0) * (p.1 - a.1) / (b.1 - a.1) + a.0 { c = !c; }
    }
    c
}

/// Group loose closed rings into shapes by nesting: an outer ring (even depth) takes the holes (odd depth) whose
/// smallest enclosing outer ring it is. Rings below [`MIN_AREA`] are dropped; returns the shapes and the drop count.
fn group_rings(rings: Vec<Vec<Pt>>) -> (Vec<Shape>, usize) {
    let (rings, dropped): (Vec<_>, Vec<_>) = rings.into_iter().partition(|r| r.len() >= 3 && ring_area(r).abs() >= MIN_AREA);
    let depth = nesting_depths(&rings);
    let mut shapes: Vec<(usize, Shape)> = vec![]; // index of the outer ring, shape
    for (i, r) in rings.iter().enumerate() { if depth[i] % 2 == 0 { shapes.push((i, Shape { rings: vec![r.clone()], closed: true, layer: 0 })); } }
    for (i, r) in rings.iter().enumerate() {
        if depth[i] % 2 == 1 {
            // the smallest outer ring that contains this hole
            let parent = shapes.iter_mut().filter(|(o, _)| ring_in_ring(r, &rings[*o])).min_by(|a, b| ring_area(&rings[a.0]).abs().partial_cmp(&ring_area(&rings[b.0]).abs()).unwrap());
            if let Some((_, s)) = parent { s.rings.push(r.clone()); }
        }
    }
    (shapes.into_iter().map(|(_, s)| s).collect(), dropped.len())
}

impl Shape {
    pub fn polygon(pts: Vec<Pt>) -> Shape { Shape { rings: vec![pts], closed: true, layer: 0 } }
    pub fn rect(cx: f64, cy: f64, w: f64, h: f64) -> Shape {
        let (x, y) = (w / 2.0, h / 2.0);
        Shape::polygon(vec![(cx - x, cy - y), (cx + x, cy - y), (cx + x, cy + y), (cx - x, cy + y)])
    }
    /// An ellipse as a polygon whose corners stay within [`CURVE_TOLERANCE`] of the true curve.
    pub fn ellipse(cx: f64, cy: f64, rx: f64, ry: f64) -> Shape {
        let n = arc_steps(rx.max(ry), std::f64::consts::TAU);
        Shape::polygon((0..n).map(|i| { let a = std::f64::consts::TAU * i as f64 / n as f64; (cx + rx * a.cos(), cy + ry * a.sin()) }).collect())
    }
    /// A rectangle with rounded corners (`r` is limited to half the shorter side).
    pub fn rounded_rect(cx: f64, cy: f64, w: f64, h: f64, r: f64) -> Shape {
        let r = r.min(w.min(h) / 2.0).max(0.0);
        if r <= 1e-9 { return Shape::rect(cx, cy, w, h); }
        let n = arc_steps(r, std::f64::consts::FRAC_PI_2).max(2);
        let mut pts = vec![];
        for (qx, qy, start) in [(1.0, 1.0, 0.0), (-1.0, 1.0, 90.0f64), (-1.0, -1.0, 180.0), (1.0, -1.0, 270.0)] {
            let (ccx, ccy) = (cx + qx * (w / 2.0 - r), cy + qy * (h / 2.0 - r));
            for i in 0..=n { let a = (start + 90.0 * i as f64 / n as f64).to_radians(); pts.push((ccx + r * a.cos(), ccy + r * a.sin())); }
        }
        Shape::polygon(pts)
    }
    /// A slot: a rectangle whose short sides are half circles (for mounting holes and cut-outs).
    pub fn slot(cx: f64, cy: f64, w: f64, h: f64) -> Shape { Shape::rounded_rect(cx, cy, w, h, w.min(h) / 2.0) }

    /// Area in mm² (holes subtract).
    pub fn area(&self) -> f64 {
        if !self.closed { return 0.0; }
        let depth = nesting_depths(&self.rings);
        self.rings.iter().zip(depth).map(|(r, d)| if d % 2 == 0 { ring_area(r).abs() } else { -ring_area(r).abs() }).sum()
    }
    /// (min x, min y, max x, max y)
    pub fn bbox(&self) -> (f64, f64, f64, f64) {
        self.rings.iter().flatten().fold((f64::MAX, f64::MAX, f64::MIN, f64::MIN), |b, p| (b.0.min(p.0), b.1.min(p.1), b.2.max(p.0), b.3.max(p.1)))
    }
    /// Is the point inside the area (even-odd over all rings)? Open paths contain nothing.
    pub fn hit(&self, p: Pt) -> bool { self.closed && self.rings.iter().filter(|r| contains(r, p)).count() % 2 == 1 }
    pub fn map(&self, f: impl Fn(Pt) -> Pt) -> Shape { Shape { rings: self.rings.iter().map(|r| r.iter().map(|p| f(*p)).collect()).collect(), closed: self.closed, layer: self.layer } }
    pub fn translate(&self, dx: f64, dy: f64) -> Shape { self.map(|p| (p.0 + dx, p.1 + dy)) }
    pub fn scale(&self, about: Pt, sx: f64, sy: f64) -> Shape { self.map(|p| (about.0 + (p.0 - about.0) * sx, about.1 + (p.1 - about.1) * sy)) }
    pub fn rotate(&self, about: Pt, degrees: f64) -> Shape {
        let (s, c) = degrees.to_radians().sin_cos();
        self.map(|p| { let (x, y) = (p.0 - about.0, p.1 - about.1); (about.0 + x * c - y * s, about.1 + x * s + y * c) })
    }
    /// Mirror across the vertical line through `x` (`horizontal = true`) or the horizontal line through `y`.
    pub fn mirror(&self, about: Pt, horizontal: bool) -> Shape {
        self.map(|p| if horizontal { (2.0 * about.0 - p.0, p.1) } else { (p.0, 2.0 * about.1 - p.1) })
    }
}

/// Corners needed for an arc of `angle` radians with radius `r` to stay within [`CURVE_TOLERANCE`] of the curve.
fn arc_steps(r: f64, angle: f64) -> usize {
    if r <= CURVE_TOLERANCE { return 8; }
    let step = 2.0 * (1.0 - CURVE_TOLERANCE / r).acos();
    ((angle / step).ceil() as usize).clamp(8, 2000)
}

fn to_int(rings: &[Vec<Pt>]) -> Vec<Vec<solidmesh_clipper::clipper6::types::IntPoint>> {
    rings.iter().map(|r| r.iter().map(|p| ip((p.0 * SCALE).round() as i64, (p.1 * SCALE).round() as i64)).collect()).collect()
}

/// `a` op `b` on two closed shapes. Returns the resulting shapes (possibly none) and the number of dropped slivers.
pub fn combine(a: &Shape, b: &Shape, op: Op) -> Result<(Vec<Shape>, usize), String> {
    if !a.closed || !b.closed { return Err("Offene Pfade können nicht verrechnet werden (erst schließen)".into()); }
    let mut c = Clipper::new();
    c.add_paths(&to_int(&a.rings), PolyType::Subject, true).map_err(|e| format!("{e:?}"))?;
    c.add_paths(&to_int(&b.rings), PolyType::Clip, true).map_err(|e| format!("{e:?}"))?;
    let ct = match op { Op::Union => ClipType::Union, Op::Subtract => ClipType::Difference, Op::Intersect => ClipType::Intersection, Op::Xor => ClipType::Xor };
    let mut sol = Vec::new();
    c.execute(ct, &mut sol, PolyFillType::EvenOdd, PolyFillType::EvenOdd).map_err(|e| format!("{e:?}"))?;
    let rings: Vec<Vec<Pt>> = sol.into_iter().map(|r| r.iter().map(|p| (p.x as f64 / SCALE, p.y as f64 / SCALE)).collect()).collect();
    Ok(group_rings(rings))
}

impl Design {
    pub fn new(size: Pt) -> Design { Design { size, shapes: vec![] } }

    /// Group flattened subpaths (as the toolpath code sees them) into shapes. Open subpaths stay single open shapes.
    pub fn from_subpaths(size: Pt, subs: Vec<(Vec<Pt>, bool)>) -> Design {
        let mut closed = vec![]; let mut shapes = vec![];
        for (pts, c) in subs { if c && pts.len() >= 3 { closed.push(pts); } else if pts.len() >= 2 { shapes.push(Shape { rings: vec![pts], closed: false, layer: 0 }); } }
        let (mut g, _) = group_rings(closed);
        g.extend(shapes);
        Design { size, shapes: g }
    }
    pub fn from_svg(svg: &str) -> Result<Design, Error> {
        if let Some(d) = Design::from_layered_svg(svg)? { return Ok(d); }
        Design::from_plain_svg(svg)
    }
    fn from_plain_svg(svg: &str) -> Result<Design, Error> {
        let size = svg_size_mm(svg)?;
        let subs = raw_subpaths(svg, &LaserVectorSettings { width_mm: size.0, height_mm: size.1, ..Default::default() })?;
        Ok(Design::from_subpaths(size, subs))
    }
    /// A file this program saved with layers: every path carries `data-layer="n"` (1 to 3). Each path is read on its own
    /// (so its holes stay holes) and gets that layer. None for any other SVG.
    fn from_layered_svg(svg: &str) -> Result<Option<Design>, Error> {
        if !svg.contains("data-layer=\"") { return Ok(None); }
        let (Some(start), Some(close)) = (svg.find("<svg"), svg.rfind("</svg>")) else { return Ok(None) };
        let Some(root_end) = svg[start..].find('>').map(|i| start + i + 1) else { return Ok(None) };
        let (head, body) = (&svg[..root_end], &svg[root_end..close]);
        let mut out = Design { size: svg_size_mm(svg)?, shapes: vec![] };
        for el in body.split("<path").skip(1) {
            let el = el.split("/>").next().unwrap_or("");
            let layer = el.split("data-layer=\"").nth(1).and_then(|t| t.split('"').next()).and_then(|t| t.parse::<u8>().ok()).unwrap_or(1).clamp(1, 3) - 1;
            let mut d = Design::from_plain_svg(&format!("{head}<path{el}/></svg>"))?;
            for sh in &mut d.shapes { sh.layer = layer; }
            out.shapes.extend(d.shapes);
        }
        Ok(Some(out))
    }
    /// The flat list the toolpath code takes: every ring with its closed flag.
    pub fn to_subpaths(&self) -> Vec<(Vec<Pt>, bool)> {
        self.shapes.iter().flat_map(|s| s.rings.iter().map(move |r| (r.clone(), s.closed))).collect()
    }
    /// An SVG of the design in millimetres, one even-odd path per shape (closed shapes filled black, so any viewer shows them). Reading it back gives the same rings.
    pub fn to_svg(&self) -> String {
        // Pixel units at 96 dpi, like the files drawing programs write: Apple's Preview shows nothing for a size in mm.
        // Reading the file back converts px to mm again, so sizes and shapes survive the round trip.
        let k = 96.0 / 25.4;
        let (w, h) = (self.size.0 * k, self.size.1 * k);
        let mut s = format!("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<svg xmlns=\"http://www.w3.org/2000/svg\" version=\"1.1\" width=\"{w:.3}\" height=\"{h:.3}\" viewBox=\"0 0 {w:.3} {h:.3}\">\n");
        let layered = self.shapes.iter().any(|s| s.layer > 0);
        for shape in &self.shapes {
            let mut d = String::new();
            for r in &shape.rings {
                for (i, p) in r.iter().enumerate() {
                    d += &format!("{}{:.3} {:.3} ", if i == 0 { "M" } else { "L" }, (p.0 + self.size.0 / 2.0) * k, (self.size.1 / 2.0 - p.1) * k);
                }
                if shape.closed { d += "Z "; }
            }
            // closed shapes are solid black (holes stay open), as in most drawings; open paths are thin lines
            // layer 1 black, layer 2 red, layer 3 blue; the data-layer attribute is what reading the file back goes by,
            // and it is written on every path once any shape is off layer 1 (a file without layers stays a plain SVG)
            let colour = ["black", "#d9381e", "#1f62e0"][shape.layer.min(2) as usize];
            let style = if shape.closed { format!("fill=\"{colour}\" stroke=\"none\" fill-rule=\"evenodd\"") } else { format!("fill=\"none\" stroke=\"{colour}\" stroke-width=\"0.75\"") };
            let tag = if layered { format!(" data-layer=\"{}\"", shape.layer + 1) } else { String::new() };
            s += &format!("<path d=\"{}\" {style}{tag}/>\n", d.trim_end());
        }
        s + "</svg>\n"
    }

    /// Combine the shapes at `picked` (in selection order: the first is the base) into new shapes that replace them.
    /// Subtract removes every other picked shape from the first. Union, intersect and xor are applied in turn.
    pub fn apply(&mut self, op: Op, picked: &[usize]) -> Result<Report, String> {
        if picked.len() < 2 { return Err("Mindestens zwei Formen wählen".into()); }
        let mut seen = std::collections::HashSet::new();
        if picked.iter().any(|&i| i >= self.shapes.len() || !seen.insert(i)) { return Err("Ungültige Auswahl".into()); }
        if picked.iter().any(|&i| !self.shapes[i].closed) { return Err("Offene Pfade können nicht verrechnet werden (erst schließen)".into()); }
        // The pieces so far never overlap, so all their rings together are one valid even-odd subject.
        let mut acc = vec![self.shapes[picked[0]].clone()];
        let mut dropped = 0;
        for &i in &picked[1..] {
            let merged = Shape { rings: acc.iter().flat_map(|s| s.rings.clone()).collect(), closed: true, layer: self.shapes[picked[0]].layer };
            let (r, d) = combine(&merged, &self.shapes[i], op)?;
            dropped += d; acc = r;
        }
        let base_layer = self.shapes[picked[0]].layer;
        for s in &mut acc { s.layer = base_layer; }
        let report = Report { slivers_dropped: dropped, result_shapes: acc.len() };
        let first = *picked.iter().min().unwrap();
        let mut rest: Vec<Shape> = vec![];
        let mut before: Vec<Shape> = vec![];
        for (i, s) in self.shapes.drain(..).enumerate() {
            if picked.contains(&i) { continue; }
            if i < first { before.push(s); } else { rest.push(s); }
        }
        before.extend(acc); before.extend(rest);
        self.shapes = before;
        Ok(report)
    }

    /// Put the shapes at `picked` on laser layer `layer` (0..=2).
    pub fn set_layer(&mut self, picked: &[usize], layer: u8) { for &i in picked { if let Some(s) = self.shapes.get_mut(i) { s.layer = layer.min(2); } } }

    /// The topmost (last drawn) shape under the point.
    pub fn pick(&self, p: Pt) -> Option<usize> { (0..self.shapes.len()).rev().find(|&i| self.shapes[i].hit(p)) }
}

/// Undo and redo over snapshots of any state.
#[derive(Debug, Default)]
pub struct History<T: Clone> { undo: Vec<T>, redo: Vec<T> }
impl<T: Clone> History<T> {
    pub fn new() -> Self { History { undo: vec![], redo: vec![] } }
    /// Call with the state BEFORE a change.
    pub fn record(&mut self, before: T) { self.undo.push(before); self.redo.clear(); if self.undo.len() > 200 { self.undo.remove(0); } }
    pub fn undo(&mut self, current: T) -> Option<T> { let p = self.undo.pop()?; self.redo.push(current); Some(p) }
    pub fn redo(&mut self, current: T) -> Option<T> { let n = self.redo.pop()?; self.undo.push(current); Some(n) }
    pub fn can_undo(&self) -> bool { !self.undo.is_empty() }
    pub fn can_redo(&self) -> bool { !self.redo.is_empty() }
}
