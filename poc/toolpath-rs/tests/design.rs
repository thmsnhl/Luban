//! Form builder: boolean operations, primitives, SVG round trip and undo.
use luban_toolpath_poc::design::*;

struct Lcg(u64);
impl Lcg {
    fn next(&mut self) -> f64 { self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407); ((self.0 >> 33) as f64) / (1u64 << 31) as f64 }
    fn range(&mut self, a: f64, b: f64) -> f64 { a + (b - a) * self.next() }
}
/// A random simple polygon: radii at sorted angles around a centre (star-shaped, so never self-intersecting).
fn random_shape(r: &mut Lcg, cx: f64, cy: f64) -> Shape {
    let n = 5 + (r.next() * 8.0) as usize;
    // one vertex per slot of the circle, so no gap reaches pi and the polygon stays simple
    let angles: Vec<f64> = (0..n).map(|i| (i as f64 + r.range(0.0, 0.8)) / n as f64 * std::f64::consts::TAU).collect();
    Shape::polygon(angles.iter().map(|a| { let rad = r.range(5.0, 25.0); (cx + rad * a.cos(), cy + rad * a.sin()) }).collect())
}
fn area(shapes: &[Shape]) -> f64 { shapes.iter().map(|s| s.area()).sum() }
fn op(a: &Shape, b: &Shape, o: Op) -> Vec<Shape> { combine(a, b, o).unwrap().0 }

#[test]
fn area_identities_on_random_shapes() {
    let mut r = Lcg(42);
    for case in 0..200 {
        let a = random_shape(&mut r, 0.0, 0.0);
        let (bx, by) = (r.range(-20.0, 20.0), r.range(-20.0, 20.0));
        let b = random_shape(&mut r, bx, by);
        let (aa, ab) = (a.area(), b.area());
        let (u, i, d, x) = (area(&op(&a, &b, Op::Union)), area(&op(&a, &b, Op::Intersect)), area(&op(&a, &b, Op::Subtract)), area(&op(&a, &b, Op::Xor)));
        let tol = 0.05; // mm² (slivers below 0.01 are dropped, integer grid is 1e-5 mm)
        assert!((u + i - aa - ab).abs() < tol, "case {case}: union {u} + intersection {i} != {aa} + {ab}");
        assert!((d + i - aa).abs() < tol, "case {case}: difference {d} + intersection {i} != {aa}");
        assert!((x - (u - i)).abs() < tol, "case {case}: xor {x} != union {u} - intersection {i}");
        assert!(u >= aa.max(ab) - tol && i <= aa.min(ab) + tol);
    }
}

#[test]
fn a_shape_with_itself() {
    let a = random_shape(&mut Lcg(7), 3.0, -2.0);
    assert!(area(&op(&a, &a, Op::Subtract)) < 0.01);
    assert!((area(&op(&a, &a, Op::Union)) - a.area()).abs() < 0.01);
    assert!((area(&op(&a, &a, Op::Intersect)) - a.area()).abs() < 0.01);
    assert!(area(&op(&a, &a, Op::Xor)) < 0.01);
}

#[test]
fn subtracting_an_inner_shape_makes_a_hole_and_adding_it_back_closes_it() {
    let plate = Shape::rect(0.0, 0.0, 40.0, 40.0);
    let hole = Shape::rect(0.0, 0.0, 10.0, 10.0);
    let r = op(&plate, &hole, Op::Subtract);
    assert_eq!(r.len(), 1);
    assert_eq!(r[0].rings.len(), 2, "outer ring and one hole");
    assert!((r[0].area() - 1500.0).abs() < 0.01);
    assert!(!r[0].hit((0.0, 0.0)) && r[0].hit((15.0, 0.0)), "the hole is not hit");
    let back = op(&r[0], &hole, Op::Union);
    assert_eq!(back.len(), 1);
    assert!((back[0].area() - 1600.0).abs() < 0.01);
}

#[test]
fn a_slot_cut_through_the_edge_splits_nothing_but_notches() {
    let plate = Shape::rect(0.0, 0.0, 40.0, 40.0);
    let notch = Shape::slot(20.0, 0.0, 12.0, 4.0); // sticks out of the right edge
    let r = op(&plate, &notch, Op::Subtract);
    assert_eq!(r.len(), 1);
    assert_eq!(r[0].rings.len(), 1, "a notch, not a hole");
    assert!(r[0].area() < 1600.0 - 10.0);
}

#[test]
fn a_bar_through_the_middle_splits_a_shape_in_two() {
    let r = op(&Shape::rect(0.0, 0.0, 40.0, 20.0), &Shape::rect(0.0, 0.0, 4.0, 40.0), Op::Subtract);
    assert_eq!(r.len(), 2);
    assert!((area(&r) - (800.0 - 80.0)).abs() < 0.01);
}

#[test]
fn touching_and_separate_shapes() {
    let (a, b) = (Shape::rect(-10.0, 0.0, 20.0, 20.0), Shape::rect(10.0, 0.0, 20.0, 20.0)); // share an edge
    let u = op(&a, &b, Op::Union);
    assert_eq!(u.len(), 1, "touching squares merge");
    assert!((u[0].area() - 800.0).abs() < 0.01);
    assert!(op(&a, &b, Op::Intersect).is_empty(), "an edge has no area");
    let far = Shape::rect(100.0, 0.0, 10.0, 10.0);
    assert_eq!(op(&a, &far, Op::Union).len(), 2, "separate shapes stay separate");
    assert!(op(&a, &far, Op::Intersect).is_empty());
    assert!((area(&op(&a, &far, Op::Subtract)) - 400.0).abs() < 0.01);
}

#[test]
fn slivers_are_dropped_and_counted() {
    // two squares that overlap by 0.01 x 5 = 0.05 mm² keep their overlap; by 0.001 x 5 = 0.005 mm² it is a sliver
    let (r, dropped) = combine(&Shape::rect(0.0, 0.0, 10.0, 10.0), &Shape::rect(10.0 - 0.001, 0.0, 10.0, 5.0), Op::Intersect).unwrap();
    assert!(r.is_empty() && dropped == 1, "{r:?} {dropped}");
    let (r, dropped) = combine(&Shape::rect(0.0, 0.0, 10.0, 10.0), &Shape::rect(10.0 - 0.01, 0.0, 10.0, 5.0), Op::Intersect).unwrap();
    assert_eq!((r.len(), dropped), (1, 0));
}

#[test]
fn open_paths_are_refused() {
    let open = Shape { rings: vec![vec![(0.0, 0.0), (10.0, 0.0), (10.0, 10.0)]], closed: false, layer: 0 };
    assert!(combine(&open, &Shape::rect(0.0, 0.0, 5.0, 5.0), Op::Union).unwrap_err().contains("Offene Pfade"));
}

#[test]
fn design_apply_replaces_the_picked_shapes_and_keeps_the_rest_in_order() {
    let mut d = Design::new((120.0, 80.0));
    d.shapes = vec![Shape::rect(-40.0, 0.0, 10.0, 10.0), Shape::rect(0.0, 0.0, 40.0, 40.0), Shape::rect(40.0, 0.0, 10.0, 10.0), Shape::rect(0.0, 0.0, 10.0, 10.0)];
    let rep = d.apply(Op::Subtract, &[1, 3]).unwrap();
    assert_eq!(rep.result_shapes, 1);
    assert_eq!(d.shapes.len(), 3);
    assert_eq!(d.shapes[0], Shape::rect(-40.0, 0.0, 10.0, 10.0));
    assert_eq!(d.shapes[1].rings.len(), 2, "the plate with a hole takes the first picked shape's place");
    assert_eq!(d.shapes[2], Shape::rect(40.0, 0.0, 10.0, 10.0));
    assert!(d.apply(Op::Union, &[0]).is_err());
    assert!(d.apply(Op::Union, &[0, 0]).is_err());
    assert!(d.apply(Op::Union, &[0, 9]).is_err());
}

#[test]
fn the_first_picked_shape_is_the_base_of_a_subtraction() {
    let mut d = Design::new((120.0, 80.0));
    d.shapes = vec![Shape::rect(0.0, 0.0, 10.0, 10.0), Shape::rect(0.0, 0.0, 40.0, 40.0)];
    d.apply(Op::Subtract, &[1, 0]).unwrap(); // big minus small
    assert!((d.shapes[0].area() - 1500.0).abs() < 0.01);
    let mut e = Design::new((120.0, 80.0));
    e.shapes = vec![Shape::rect(0.0, 0.0, 10.0, 10.0), Shape::rect(0.0, 0.0, 40.0, 40.0)];
    e.apply(Op::Subtract, &[0, 1]).unwrap(); // small minus big: nothing left
    assert!(e.shapes.is_empty());
}

#[test]
fn union_of_three_shapes() {
    let mut d = Design::new((120.0, 80.0));
    d.shapes = vec![Shape::rect(-10.0, 0.0, 15.0, 10.0), Shape::rect(0.0, 0.0, 15.0, 10.0), Shape::rect(10.0, 0.0, 15.0, 10.0)];
    d.apply(Op::Union, &[0, 1, 2]).unwrap();
    assert_eq!(d.shapes.len(), 1);
    assert!((d.shapes[0].area() - 35.0 * 10.0).abs() < 0.01);
}

#[test]
fn primitives_have_the_right_size_and_stay_within_tolerance() {
    let c = Shape::ellipse(0.0, 0.0, 10.0, 10.0);
    let worst = c.rings[0].iter().map(|p| (p.0.hypot(p.1) - 10.0).abs()).fold(0.0, f64::max);
    assert!(worst < 1e-9, "corners lie on the circle");
    // the middle of an edge is the farthest the polygon strays from the circle
    let mid = |i: usize| { let (a, b) = (c.rings[0][i], c.rings[0][(i + 1) % c.rings[0].len()]); (((a.0 + b.0) / 2.0).hypot((a.1 + b.1) / 2.0) - 10.0).abs() };
    assert!((0..c.rings[0].len()).all(|i| mid(i) <= CURVE_TOLERANCE + 1e-9));
    assert!((c.area() - std::f64::consts::PI * 100.0).abs() < 0.5);
    let s = Shape::slot(0.0, 0.0, 20.0, 6.0);
    let b = s.bbox();
    assert!((b.2 - b.0 - 20.0).abs() < 1e-9 && (b.3 - b.1 - 6.0).abs() < 1e-9);
    assert!((s.area() - (14.0 * 6.0 + std::f64::consts::PI * 9.0)).abs() < 0.3);
}

#[test]
fn transforms() {
    let r = Shape::rect(10.0, 0.0, 20.0, 10.0);
    let t = r.translate(5.0, -3.0).bbox();
    assert_eq!((t.0, t.1, t.2, t.3), (5.0, -8.0, 25.0, 2.0));
    let s = r.scale((0.0, 0.0), 2.0, 0.5);
    assert!((s.area() - r.area()).abs() < 1e-9);
    let q = r.rotate((0.0, 0.0), 90.0).bbox();
    assert!((q.0 + 5.0).abs() < 1e-9 && (q.1 - 0.0).abs() < 1e-9 && (q.2 - 5.0).abs() < 1e-9 && (q.3 - 20.0).abs() < 1e-9, "{q:?}");
    let m = r.mirror((0.0, 0.0), true).bbox();
    assert!((m.0 + 20.0).abs() < 1e-9 && (m.2 + 0.0).abs() < 1e-9);
    assert!((r.rotate((3.0, 4.0), 37.0).area() - r.area()).abs() < 1e-9);
}

#[test]
fn pick_takes_the_topmost_shape_and_respects_holes() {
    let mut d = Design::new((120.0, 80.0));
    d.shapes = vec![Shape::rect(0.0, 0.0, 40.0, 40.0), Shape::rect(0.0, 0.0, 10.0, 10.0)];
    assert_eq!(d.pick((0.0, 0.0)), Some(1));
    assert_eq!(d.pick((15.0, 0.0)), Some(0));
    assert_eq!(d.pick((50.0, 0.0)), None);
    d.apply(Op::Subtract, &[0, 1]).unwrap();
    assert_eq!(d.pick((0.0, 0.0)), None, "the hole is empty");
}

#[test]
fn svg_round_trip_keeps_shapes_holes_and_areas() {
    let mut d = Design::new((120.0, 80.0));
    let plate = op(&Shape::rect(5.0, -3.0, 60.0, 40.0), &Shape::ellipse(5.0, -3.0, 8.0, 5.0), Op::Subtract).remove(0);
    d.shapes = vec![plate, Shape::slot(-40.0, 20.0, 18.0, 5.0)];
    let svg = d.to_svg();
    let back = Design::from_svg(&svg).unwrap();
    assert!((back.size.0 - 120.0).abs() < 0.01 && (back.size.1 - 80.0).abs() < 0.01);
    assert_eq!(back.shapes.len(), 2);
    assert_eq!(back.shapes.iter().map(|s| s.rings.len()).sum::<usize>(), d.shapes.iter().map(|s| s.rings.len()).sum::<usize>());
    for (a, b) in d.shapes.iter().zip(&back.shapes) { assert!((a.area() - b.area()).abs() < 0.05, "{} vs {}", a.area(), b.area()); }
    // and the toolpath code sees the same rings
    assert_eq!(d.to_subpaths().len(), back.to_subpaths().len());
}

#[test]
fn loading_an_svg_groups_holes_with_their_plate() {
    let svg = "<svg xmlns='http://www.w3.org/2000/svg' width='100mm' height='60mm' viewBox='0 0 100 60'><path fill-rule='evenodd' d='M10 10H90V50H10Z M40 20H60V40H40Z M15 15H25V25H15Z'/></svg>";
    let d = Design::from_svg(svg).unwrap();
    assert_eq!(d.shapes.len(), 1, "one plate with two holes");
    assert_eq!(d.shapes[0].rings.len(), 3);
    assert!((d.shapes[0].area() - (80.0 * 40.0 - 20.0 * 20.0 - 100.0)).abs() < 0.01);
    let nested = "<svg xmlns='http://www.w3.org/2000/svg' width='100mm' height='100mm' viewBox='0 0 100 100'><path d='M0 0H100V100H0Z M10 10H90V90H10Z M30 30H70V70H30Z'/></svg>";
    let d = Design::from_svg(nested).unwrap();
    assert_eq!(d.shapes.len(), 2, "plate with a hole, and an island inside the hole");
}

#[test]
fn history_undoes_and_redoes_exactly() {
    let mut h = History::new();
    let mut d = Design::new((120.0, 80.0));
    let s0 = d.clone();
    h.record(d.clone()); d.shapes.push(Shape::rect(0.0, 0.0, 10.0, 10.0));
    let s1 = d.clone();
    h.record(d.clone()); d.shapes.push(Shape::ellipse(20.0, 0.0, 5.0, 5.0));
    let s2 = d.clone();
    assert!(h.can_undo() && !h.can_redo());
    d = h.undo(d).unwrap(); assert_eq!(d, s1);
    d = h.undo(d).unwrap(); assert_eq!(d, s0);
    assert!(h.undo(d.clone()).is_none());
    d = h.redo(d).unwrap(); assert_eq!(d, s1);
    d = h.redo(d).unwrap(); assert_eq!(d, s2);
    assert!(h.redo(d.clone()).is_none());
    // a new change after an undo drops the redo branch
    d = h.undo(d).unwrap();
    h.record(d.clone()); d.shapes.push(Shape::rect(5.0, 5.0, 2.0, 2.0));
    assert!(!h.can_redo());
}

#[test]
fn partly_overlapping_shapes_stay_separate_after_a_save_and_load() {
    let mut d = Design::new((120.0, 80.0));
    d.shapes = vec![Shape::rect(-20.0, 0.0, 40.0, 40.0), Shape::rect(5.0, 0.0, 30.0, 20.0), Shape::ellipse(-20.0, 0.0, 5.0, 5.0)];
    let back = Design::from_svg(&d.to_svg()).unwrap();
    // the two rectangles overlap and stay two shapes; the circle lies fully inside the first one and becomes its hole
    assert_eq!(back.shapes.len(), 2);
    let mut areas: Vec<i64> = back.shapes.iter().map(|s| s.area().round() as i64).collect();
    areas.sort();
    assert_eq!(areas[0], 600);
    assert!((areas[1] as f64 - (1600.0 - std::f64::consts::PI * 25.0)).abs() < 1.5, "plate with the circle as a hole: {areas:?}");
}

#[test]
fn layers_survive_moves_and_operations() {
    let mut d = Design { size: (100.0, 100.0), shapes: vec![Shape::rect(0.0, 0.0, 20.0, 20.0), Shape::rect(5.0, 0.0, 20.0, 20.0), Shape::rect(40.0, 0.0, 10.0, 10.0)] };
    d.set_layer(&[0, 1], 2);
    d.set_layer(&[2], 1);
    assert_eq!(d.shapes[2].translate(1.0, 1.0).layer, 1);
    d.apply(Op::Union, &[0, 1]).unwrap();
    assert_eq!(d.shapes.len(), 2);
    assert_eq!(d.shapes[0].layer, 2, "the union keeps the first picked shape's layer");
    assert_eq!(d.shapes[1].layer, 1);
    d.set_layer(&[0], 9);
    assert_eq!(d.shapes[0].layer, 2, "layers are 0..=2");
}

#[test]
fn layers_survive_a_save_and_load() {
    let mut d = Design { size: (100.0, 80.0), shapes: vec![Shape::rect(-20.0, 0.0, 20.0, 20.0), Shape::rect(20.0, 0.0, 20.0, 20.0), Shape::rect(0.0, 20.0, 60.0, 8.0)] };
    // a plate with a hole on layer 3
    d.shapes.push(Shape { rings: vec![Shape::rect(0.0, -25.0, 30.0, 20.0).rings[0].clone(), Shape::rect(0.0, -25.0, 10.0, 8.0).rings[0].clone()], closed: true, layer: 0 });
    d.shapes.push(Shape { rings: vec![vec![(-40.0, -30.0), (-30.0, -30.0), (-30.0, -20.0)]], closed: false, layer: 0 });
    d.set_layer(&[1], 1); d.set_layer(&[3], 2); d.set_layer(&[4], 1);
    let svg = d.to_svg();
    assert!(svg.contains("data-layer=\"2\"") && svg.contains("data-layer=\"3\"") && svg.contains("data-layer=\"1\""));
    let back = Design::from_svg(&svg).unwrap();
    assert_eq!(back.shapes.len(), 5);
    let layers: Vec<u8> = back.shapes.iter().map(|s| s.layer).collect();
    assert_eq!(layers, vec![0, 1, 0, 2, 1]);
    assert_eq!(back.shapes[3].rings.len(), 2, "the hole is still a hole");
    assert!(!back.shapes[4].closed);
    // no layers: a plain file
    let plain = Design { size: (10.0, 10.0), shapes: vec![Shape::rect(0.0, 0.0, 4.0, 4.0)] }.to_svg();
    assert!(!plain.contains("data-layer"));
}
