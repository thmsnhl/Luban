//! Dragging on the canvas: where the handles are, what a drag does to the selection, and snapping.
//! Pure geometry with no UI, so it can be tested on its own. Millimetres have Y pointing up, pixels Y down.
use luban_toolpath_poc::design::Shape;

pub type Pt = (f64, f64);
/// (min x, min y, max x, max y) in mm
pub type BBox = (f64, f64, f64, f64);

/// The mapping between millimetres (origin at the middle of the document) and canvas pixels.
#[derive(Clone, Copy, Debug)]
pub struct Xf { pub w: f64, pub h: f64, pub base: f64, pub pan: Pt }
impl Xf {
    pub fn px(&self, p: Pt) -> Pt { (self.w / 2.0 + self.pan.0 + p.0 * self.base, self.h / 2.0 + self.pan.1 - p.1 * self.base) }
    pub fn mm(&self, q: Pt) -> Pt { ((q.0 - self.w / 2.0 - self.pan.0) / self.base, -(q.1 - self.h / 2.0 - self.pan.1) / self.base) }
}

/// A grip on the selection: a corner or edge (-1 left/top, 0 middle, 1 right/bottom, as seen on screen) or the rotation knob.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Handle { Scale(i8, i8), Rotate }
pub const HANDLES: [Handle; 9] = [Handle::Scale(-1, -1), Handle::Scale(0, -1), Handle::Scale(1, -1), Handle::Scale(1, 0),
    Handle::Scale(1, 1), Handle::Scale(0, 1), Handle::Scale(-1, 1), Handle::Scale(-1, 0), Handle::Rotate];

pub fn union_bbox(boxes: impl IntoIterator<Item = BBox>) -> Option<BBox> {
    boxes.into_iter().reduce(|a, b| (a.0.min(b.0), a.1.min(b.1), a.2.max(b.2), a.3.max(b.3)))
}
pub fn centre(bb: BBox) -> Pt { ((bb.0 + bb.2) / 2.0, (bb.1 + bb.3) / 2.0) }

/// Where a handle sits on the canvas. The rotation knob floats `rot_offset` pixels above the top edge.
pub fn handle_px(bb: BBox, xf: &Xf, h: Handle, rot_offset: f64) -> Pt {
    let (a, b) = (xf.px((bb.0, bb.3)), xf.px((bb.2, bb.1))); // top-left and bottom-right on screen
    let (cx, cy, hw, hh) = ((a.0 + b.0) / 2.0, (a.1 + b.1) / 2.0, (b.0 - a.0) / 2.0, (b.1 - a.1) / 2.0);
    match h { Handle::Scale(ax, ay) => (cx + ax as f64 * hw, cy + ay as f64 * hh), Handle::Rotate => (cx, a.1 - rot_offset) }
}

/// The handle under a pixel position, if any (the closest when several are in reach).
pub fn hit_handle(bb: BBox, xf: &Xf, p: Pt, reach: f64, rot_offset: f64) -> Option<Handle> {
    HANDLES.iter().map(|&h| { let q = handle_px(bb, xf, h, rot_offset); (h, (q.0 - p.0).hypot(q.1 - p.1)) })
        .filter(|(_, d)| *d <= reach).min_by(|a, b| a.1.partial_cmp(&b.1).unwrap()).map(|(h, _)| h)
}

/// Cursor shape ids understood by the UI: 0 arrow, 1 move, 2 diagonal ↘, 3 diagonal ↗, 4 horizontal, 5 vertical, 6 grab.
pub fn cursor_for(h: Option<Handle>) -> i32 {
    match h { None => 0, Some(Handle::Rotate) => 6,
        Some(Handle::Scale(ax, ay)) => if ax != 0 && ay != 0 { if ax == ay { 2 } else { 3 } } else if ax != 0 { 4 } else { 5 } }
}

/// What a drag does to the shapes it grabbed.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Tf { Move(f64, f64), Scale(Pt, f64, f64), Rotate(Pt, f64) }

pub fn apply(orig: &[(usize, Shape)], tf: &Tf) -> Vec<(usize, Shape)> {
    orig.iter().map(|(i, s)| (*i, match *tf {
        Tf::Move(dx, dy) => s.translate(dx, dy),
        Tf::Scale(about, sx, sy) => s.scale(about, sx, sy),
        Tf::Rotate(about, deg) => s.rotate(about, deg),
    })).collect()
}

/// Scale by dragging a handle to `cur` (mm). The opposite side stays put. Corners keep the proportions, edges stretch
/// one direction. The size can shrink to 1 % and grow to 100× but never flips.
pub fn scale_for(bb: BBox, h: Handle, cur: Pt) -> Tf {
    let Handle::Scale(ax, ay) = h else { return Tf::Move(0.0, 0.0) };
    let c = centre(bb);
    // on screen "top" is the larger Y in mm
    let start = (match ax { -1 => bb.0, 1 => bb.2, _ => c.0 }, match ay { -1 => bb.3, 1 => bb.1, _ => c.1 });
    let anchor = (match ax { -1 => bb.2, 1 => bb.0, _ => c.0 }, match ay { -1 => bb.1, 1 => bb.3, _ => c.1 });
    let (vx, vy) = (start.0 - anchor.0, start.1 - anchor.1);
    let (ux, uy) = (cur.0 - anchor.0, cur.1 - anchor.1);
    let clamp = |f: f64| if f.is_finite() { f.clamp(0.01, 100.0) } else { 1.0 };
    let (sx, sy) = if ax != 0 && ay != 0 {
        let l2 = vx * vx + vy * vy;
        if l2 < 1e-12 { (1.0, 1.0) } else { let f = clamp((ux * vx + uy * vy) / l2); (f, f) }
    } else if ax != 0 { (if vx.abs() < 1e-9 { 1.0 } else { clamp(ux / vx) }, 1.0) }
    else { (1.0, if vy.abs() < 1e-9 { 1.0 } else { clamp(uy / vy) }) };
    Tf::Scale(anchor, sx, sy)
}

pub fn angle_deg(from: Pt, to: Pt) -> f64 { (to.1 - from.1).atan2(to.0 - from.0).to_degrees() }

/// Rotate about the middle of the selection by the angle the pointer has swept since `start` (the angle of the
/// press point as seen from the middle). Snaps to multiples of 15° when within 4° of one.
pub fn rotate_for(about: Pt, start: f64, cur: Pt) -> Tf {
    let mut d = (angle_deg(about, cur) - start) % 360.0;
    if d > 180.0 { d -= 360.0 } else if d <= -180.0 { d += 360.0 }
    let near = (d / 15.0).round() * 15.0;
    if (d - near).abs() <= 4.0 { d = near; }
    Tf::Rotate(about, d)
}

/// Snap a move of `bb` by (dx, dy) so its left, middle or right edge lines up with that of another shape (or with the
/// middle of the document), and the same for top, middle and bottom. Returns the adjusted offset and the guide lines
/// to draw: `(true, x)` is a vertical line at x, `(false, y)` a horizontal one at y. `tol` is in mm.
pub fn snap_move(bb: BBox, dx: f64, dy: f64, others: &[BBox], tol: f64) -> (f64, f64, Vec<(bool, f64)>) {
    let moved = (bb.0 + dx, bb.1 + dy, bb.2 + dx, bb.3 + dy);
    let pick = |mine: [f64; 3], theirs: Vec<f64>| -> Option<(f64, f64)> { // (adjustment, guide position)
        let mut best: Option<(f64, f64)> = None;
        for m in mine { for &t in &theirs {
            let d = t - m;
            if d.abs() <= tol && best.map_or(true, |(b, _)| d.abs() < b.abs()) { best = Some((d, t)); }
        } }
        best
    };
    let mut xs = vec![0.0]; let mut ys = vec![0.0];
    for o in others { xs.extend([o.0, (o.0 + o.2) / 2.0, o.2]); ys.extend([o.1, (o.1 + o.3) / 2.0, o.3]); }
    let sx = pick([moved.0, (moved.0 + moved.2) / 2.0, moved.2], xs);
    let sy = pick([moved.1, (moved.1 + moved.3) / 2.0, moved.3], ys);
    let mut guides = vec![];
    if let Some((_, g)) = sx { guides.push((true, g)); }
    if let Some((_, g)) = sy { guides.push((false, g)); }
    (dx + sx.map_or(0.0, |s| s.0), dy + sy.map_or(0.0, |s| s.0), guides)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn xf() -> Xf { Xf { w: 800.0, h: 600.0, base: 4.0, pan: (10.0, -20.0) } }
    fn sq(x: f64, y: f64, s: f64) -> (usize, Shape) { (0, Shape::rect(x, y, s, s)) }
    fn bb_of(s: &[(usize, Shape)]) -> BBox { union_bbox(s.iter().map(|(_, s)| s.bbox())).unwrap() }

    #[test]
    fn pixels_and_millimetres_convert_both_ways() {
        let x = xf();
        for p in [(0.0, 0.0), (12.5, -7.0), (-60.0, 33.3)] { let q = x.mm(x.px(p)); assert!((q.0 - p.0).abs() < 1e-9 && (q.1 - p.1).abs() < 1e-9); }
        let up = x.px((0.0, 10.0)); let origin = x.px((0.0, 0.0)); assert!(up.1 < origin.1, "Y points up in mm, down on screen");
    }
    #[test]
    fn handles_sit_on_the_box_and_are_hit_by_the_nearest() {
        let bb = (-10.0, -5.0, 10.0, 5.0); let x = xf();
        let tl = handle_px(bb, &x, Handle::Scale(-1, -1), 26.0);
        assert_eq!(tl, x.px((-10.0, 5.0)), "top left on screen is the largest Y in mm");
        assert_eq!(hit_handle(bb, &x, (tl.0 + 3.0, tl.1 - 2.0), 8.0, 26.0), Some(Handle::Scale(-1, -1)));
        let rot = handle_px(bb, &x, Handle::Rotate, 26.0);
        assert!((rot.1 - (x.px((0.0, 5.0)).1 - 26.0)).abs() < 1e-9);
        assert_eq!(hit_handle(bb, &x, rot, 8.0, 26.0), Some(Handle::Rotate));
        assert_eq!(hit_handle(bb, &x, x.px((0.0, 0.0)), 8.0, 26.0), None, "the middle of the box is not a handle");
        assert_eq!(cursor_for(Some(Handle::Scale(1, 1))), 2); assert_eq!(cursor_for(Some(Handle::Scale(1, -1))), 3);
        assert_eq!(cursor_for(Some(Handle::Scale(-1, 0))), 4); assert_eq!(cursor_for(Some(Handle::Scale(0, 1))), 5);
        assert_eq!(cursor_for(None), 0);
    }
    #[test]
    fn dragging_a_corner_scales_about_the_opposite_corner() {
        let s = vec![sq(0.0, 0.0, 20.0)]; let bb = bb_of(&s); // -10..10
        // drag the top-right corner (screen) from (10,10) to (30,30): doubles in both directions, bottom-left stays
        let tf = scale_for(bb, Handle::Scale(1, -1), (30.0, 30.0));
        let r = apply(&s, &tf); let nb = bb_of(&r);
        assert!((nb.0 - -10.0).abs() < 1e-9 && (nb.1 - -10.0).abs() < 1e-9 && (nb.2 - 30.0).abs() < 1e-9 && (nb.3 - 30.0).abs() < 1e-9, "{nb:?}");
        // proportions are kept even if the pointer goes sideways: only the part along the diagonal counts
        let tf = scale_for(bb, Handle::Scale(1, -1), (30.0, 10.0));
        if let Tf::Scale(_, sx, sy) = tf { assert!((sx - sy).abs() < 1e-9 && sx > 1.0); } else { panic!() }
    }
    #[test]
    fn dragging_an_edge_stretches_one_direction_only() {
        let s = vec![sq(0.0, 0.0, 20.0)]; let bb = bb_of(&s);
        let r = apply(&s, &scale_for(bb, Handle::Scale(1, 0), (20.0, 99.0))); let nb = bb_of(&r);
        assert!((nb.0 - -10.0).abs() < 1e-9 && (nb.2 - 20.0).abs() < 1e-9 && (nb.1 - -10.0).abs() < 1e-9 && (nb.3 - 10.0).abs() < 1e-9, "{nb:?}");
        let r = apply(&s, &scale_for(bb, Handle::Scale(0, 1), (0.0, -30.0))); let nb = bb_of(&r); // bottom edge on screen = small Y
        assert!((nb.3 - 10.0).abs() < 1e-9 && (nb.1 - -30.0).abs() < 1e-9 && (nb.2 - 10.0).abs() < 1e-9, "{nb:?}");
    }
    #[test]
    fn scaling_never_flips_or_vanishes() {
        let bb = (-10.0, -10.0, 10.0, 10.0);
        // pointer dragged past the opposite corner
        let Tf::Scale(_, sx, sy) = scale_for(bb, Handle::Scale(1, 1), (-50.0, 50.0)) else { panic!() };
        assert_eq!((sx, sy), (0.01, 0.01));
        let Tf::Scale(_, sx, _) = scale_for(bb, Handle::Scale(1, 0), (1e9, 0.0)) else { panic!() };
        assert_eq!(sx, 100.0);
        // a flat selection (zero height) has nothing to stretch vertically
        let Tf::Scale(_, _, sy) = scale_for((0.0, 0.0, 10.0, 0.0), Handle::Scale(0, 1), (0.0, 5.0)) else { panic!() };
        assert_eq!(sy, 1.0);
    }
    #[test]
    fn rotating_follows_the_pointer_and_snaps_to_15_degrees() {
        let c = (0.0, 0.0); let start = angle_deg(c, (0.0, 10.0)); // grabbed at the top: 90°
        let Tf::Rotate(_, d) = rotate_for(c, start, (-10.0, 0.0)) else { panic!() }; assert!((d - 90.0).abs() < 1e-9, "a quarter turn anticlockwise");
        let Tf::Rotate(_, d) = rotate_for(c, start, (10.0, 0.0)) else { panic!() }; assert!((d + 90.0).abs() < 1e-9);
        // 7° off a multiple of 15 stays free, 2° off snaps
        let a = |deg: f64| (10.0 * (90.0 + deg).to_radians().cos(), 10.0 * (90.0 + deg).to_radians().sin());
        let Tf::Rotate(_, d) = rotate_for(c, start, a(22.0)) else { panic!() }; assert!((d - 22.0).abs() < 1e-9);
        let Tf::Rotate(_, d) = rotate_for(c, start, a(32.0)) else { panic!() }; assert!((d - 30.0).abs() < 1e-9);
        // crossing the ±180° line takes the short way round
        let Tf::Rotate(_, d) = rotate_for(c, 170.0, (10.0 * 190.0f64.to_radians().cos(), 10.0 * 190.0f64.to_radians().sin())) else { panic!() };
        assert!((d - 15.0).abs() < 1e-9 || (d - 20.0).abs() < 1e-9, "{d}");
    }
    #[test]
    fn rotating_a_selection_turns_the_shapes() {
        let s = vec![(0, Shape::rect(0.0, 0.0, 40.0, 10.0))];
        let r = apply(&s, &Tf::Rotate((0.0, 0.0), 90.0)); let b = bb_of(&r);
        assert!((b.2 - b.0 - 10.0).abs() < 1e-6 && (b.3 - b.1 - 40.0).abs() < 1e-6);
    }
    #[test]
    fn moves_snap_to_edges_and_centres_of_other_shapes() {
        let mine = (0.0, 0.0, 10.0, 10.0);
        let other = [(30.0, 20.0, 50.0, 40.0)];
        // moving right by 19.6: the right edge (29.6) is 0.4 off the other's left edge (30)
        let (dx, dy, g) = snap_move(mine, 19.6, 50.0, &other, 1.0);
        assert!((dx - 20.0).abs() < 1e-9 && dy == 50.0 && g == vec![(true, 30.0)]);
        // vertical: centre y 25 + ... other's middle is y 30; my middle after moving by 24.8 is 29.8
        let (_, dy, g) = snap_move(mine, 100.0, 24.8, &other, 1.0);
        assert!((dy - 25.0).abs() < 1e-9 && g.contains(&(false, 30.0)));
        // out of reach: nothing changes
        let (dx, dy, g) = snap_move(mine, 12.0, 6.0, &other, 1.0);
        assert_eq!((dx, dy), (12.0, 6.0)); assert!(g.is_empty() || g.iter().all(|x| x.1 == 0.0), "only the document middle may match: {g:?}");
        // the middle of the document attracts too
        let (dx, _, g) = snap_move((20.0, 0.0, 30.0, 10.0), -24.7, 0.0, &[], 1.0);
        assert!((dx + 25.0).abs() < 1e-9 && g.contains(&(true, 0.0)), "centre x 25 - 24.7 = 0.3 from the middle");
    }
    #[test]
    fn a_move_applies_to_every_selected_shape() {
        let s = vec![sq(0.0, 0.0, 10.0), (1, Shape::rect(30.0, 0.0, 10.0, 10.0))];
        let r = apply(&s, &Tf::Move(5.0, -2.0));
        assert_eq!(r.len(), 2); assert_eq!(r[1].0, 1);
        let b = bb_of(&r); assert!((b.0 - 0.0).abs() < 1e-9 && (b.3 - 3.0).abs() < 1e-9);
    }
}
