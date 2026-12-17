//! Geometry checks for the inside tool path (the reference engine has no such mode, so there is no oracle).
use luban_toolpath_poc::cnc::*;

fn dist_to_seg(p: (f64, f64), a: (f64, f64), b: (f64, f64)) -> f64 {
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    let l2 = dx * dx + dy * dy;
    let t = if l2 == 0.0 { 0.0 } else { (((p.0 - a.0) * dx + (p.1 - a.1) * dy) / l2).clamp(0.0, 1.0) };
    (p.0 - a.0 - t * dx).hypot(p.1 - a.1 - t * dy)
}
fn min_dist(p: (f64, f64), poly: &[(f64, f64)]) -> f64 {
    (0..poly.len()).map(|i| dist_to_seg(p, poly[i], poly[(i + 1) % poly.len()])).fold(f64::MAX, f64::min)
}
fn inside(p: (f64, f64), poly: &[(f64, f64)]) -> bool {
    let mut c = false;
    for i in 0..poly.len() {
        let (a, b) = (poly[i], poly[(i + 1) % poly.len()]);
        if (a.1 > p.1) != (b.1 > p.1) && p.0 < (b.0 - a.0) * (p.1 - a.1) / (b.1 - a.1) + a.0 { c = !c; }
    }
    c
}
fn star() -> Vec<(f64, f64)> {
    (0..10).map(|k| { let r = if k % 2 == 0 { 38.0 } else { 17.0 }; let a = std::f64::consts::PI * k as f64 / 5.0; (r * a.cos(), r * a.sin()) }).collect()
}

#[test]
fn square_shrinks_by_the_tool_radius() {
    let sq = vec![(-20.0, -20.0), (20.0, -20.0), (20.0, 20.0), (-20.0, 20.0)];
    let rings = inside_rings(&[(sq, true)], 1.5875);
    assert_eq!(rings.len(), 1);
    let xs: Vec<f64> = rings[0].0.iter().map(|p| p.0).collect();
    let (lo, hi) = (xs.iter().cloned().fold(f64::MAX, f64::min), xs.iter().cloned().fold(f64::MIN, f64::max));
    assert!((lo + 18.4125).abs() < 0.002 && (hi - 18.4125).abs() < 0.002, "{lo} {hi}");
}

#[test]
fn star_ring_stays_inside_and_one_radius_from_the_edge() {
    let poly = star();
    let r = 1.5875;
    let rings = inside_rings(&[(poly.clone(), true)], r);
    assert!(!rings.is_empty());
    for (ring, _) in &rings {
        for &p in ring {
            assert!(inside(p, &poly), "{p:?} outside the shape");
            assert!(min_dist(p, &poly) >= r - 0.01, "{p:?} closer than the tool radius");
        }
        // every ring point of a convex corner or an arc sits exactly one radius away; at least some must
        assert!(ring.iter().any(|&p| (min_dist(p, &poly) - r).abs() < 0.01));
    }
}

#[test]
fn shapes_narrower_than_the_tool_give_nothing_and_open_paths_are_skipped() {
    let thin = vec![(-20.0, -2.0), (20.0, -2.0), (20.0, 2.0), (-20.0, 2.0)];
    assert!(inside_rings(&[(thin, true)], 3.0).is_empty());
    let open = vec![(-20.0, 0.0), (20.0, 0.0), (20.0, 10.0)];
    assert!(inside_rings(&[(open, false)], 1.0).is_empty());
}

#[test]
fn shapes_are_independent() {
    let a = vec![(-30.0, -10.0), (-10.0, -10.0), (-10.0, 10.0), (-30.0, 10.0)];
    let b = vec![(10.0, -10.0), (30.0, -10.0), (30.0, 10.0), (10.0, 10.0)];
    assert_eq!(inside_rings(&[(a, true), (b, true)], 1.0).len(), 2);
}

#[test]
fn full_toolpath_for_inside_mode() {
    let svg = "<svg xmlns='http://www.w3.org/2000/svg' width='120' height='80' viewBox='0 0 120 80'><rect x='20' y='20' width='80' height='40' fill='none' stroke='black'/></svg>";
    let s = CncPathSettings { width_mm: 120.0, height_mm: 80.0, target_depth: 1.0, step_down: 1.0, path_type: PathType::Inside, ..Default::default() };
    let tp = cnc_path_toolpath(svg, &s).unwrap();
    let max_x = tp["data"].as_array().unwrap().iter().filter_map(|c| c["X"].as_f64()).fold(f64::MIN, f64::max);
    assert!((max_x - (40.0 - 1.5875)).abs() < 0.01, "max X {max_x}");
}
