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

fn bbox(r: &[(f64, f64)]) -> (f64, f64, f64, f64) {
    r.iter().fold((f64::MAX, f64::MAX, f64::MIN, f64::MIN), |b, p| (b.0.min(p.0), b.1.min(p.1), b.2.max(p.0), b.3.max(p.1)))
}
fn square(c: f64, h: f64) -> Vec<(f64, f64)> { vec![(c - h, c - h), (c + h, c - h), (c + h, c + h), (c - h, c + h)] }

#[test]
fn a_hole_grows_while_the_outer_boundary_shrinks() {
    // 40x40 plate with a 10x10 hole; the tool (r = 1.5875) must stay out of the hole and inside the plate
    let rings = inside_rings(&[(square(0.0, 20.0), true), (square(0.0, 5.0), true)], 1.5875);
    assert_eq!(rings.len(), 2, "{rings:?}");
    let mut half: Vec<f64> = rings.iter().map(|(r, _)| { let b = bbox(r); (b.2 - b.0) / 2.0 }).collect();
    half.sort_by(|a, b| a.partial_cmp(b).unwrap());
    assert!((half[0] - (5.0 + 1.5875)).abs() < 0.01 && (half[1] - (20.0 - 1.5875)).abs() < 0.01, "{half:?}");
}

#[test]
fn the_hole_is_found_whichever_way_the_shapes_are_wound() {
    let mut hole = square(0.0, 5.0); hole.reverse();
    assert_eq!(inside_rings(&[(square(0.0, 20.0), true), (hole, true)], 1.0).len(), 2);
    let mut outer = square(0.0, 20.0); outer.reverse();
    assert_eq!(inside_rings(&[(outer, true), (square(0.0, 5.0), true)], 1.0).len(), 2);
}

#[test]
fn climb_and_conventional_set_the_travel_direction() {
    let sq = (square(0.0, 20.0), true);
    let area = |r: &Vec<(Vec<(f64, f64)>, bool)>| signed_area_of(&r[0].0);
    // outside cut, wall inside the ring: climb = counter-clockwise
    assert!(area(&apply_direction(vec![sq.clone()], false, true)) > 0.0);
    assert!(area(&apply_direction(vec![sq.clone()], false, false)) < 0.0);
    // inside cut, wall outside the ring: climb = clockwise
    assert!(area(&apply_direction(vec![sq.clone()], true, true)) < 0.0);
    assert!(area(&apply_direction(vec![sq.clone()], true, false)) > 0.0);
    // the start vertex is kept
    assert_eq!(apply_direction(vec![sq.clone()], true, true)[0].0[0], sq.0[0]);
    // a hole turns the other way from its plate
    let r = apply_direction(vec![sq.clone(), (square(0.0, 5.0), true)], true, true);
    assert!(signed_area_of(&r[0].0) < 0.0 && signed_area_of(&r[1].0) > 0.0);
}
fn signed_area_of(r: &[(f64, f64)]) -> f64 { (0..r.len()).map(|i| { let (a, b) = (r[i], r[(i + 1) % r.len()]); a.0 * b.1 - b.0 * a.1 }).sum::<f64>() / 2.0 }

#[test]
fn pocket_with_islands_leaves_the_hole_alone() {
    // 60x40 plate with a 10x10 hole, as one even-odd path (hole centred on the plate)
    let svg = "<svg xmlns='http://www.w3.org/2000/svg' width='120' height='80' viewBox='0 0 120 80'><path fill-rule='evenodd' fill='none' stroke='black' d='M30 20H90V60H30Z M55 35H65V45H55Z'/></svg>";
    let mut s = CncPathSettings { width_mm: 120.0, height_mm: 80.0, target_depth: 1.0, step_down: 1.0, step_over: 1.0, path_type: PathType::Pocket, ..Default::default() };
    let cut_points = |tp: &serde_json::Value| -> Vec<(f64, f64)> {
        let (mut x, mut y) = (0.0, 0.0); let mut v = vec![];
        for c in tp["data"].as_array().unwrap() {
            if c["G"].is_null() { continue; }
            let nx = c["X"].as_f64().unwrap_or(x); let ny = c["Y"].as_f64().unwrap_or(y);
            if c["G"] == 1 && c["Z"].is_null() {
                // sample along the move: a row can cross the hole without an end point inside it
                let n = (((nx - x).hypot(ny - y)) / 0.1).ceil().max(1.0) as usize;
                for i in 1..=n { let t = i as f64 / n as f64; v.push((x + (nx - x) * t, y + (ny - y) * t)); }
            }
            x = nx; y = ny;
        }
        v
    };
    // the tool may not come closer to the hole than its radius (the zone has rounded corners)
    let in_hole = |p: &(f64, f64)| (p.0.abs() - 5.0).max(0.0).hypot((p.1.abs() - 5.0).max(0.0)) < 1.5875 - 0.01;
    // the reference engine hatches straight over the hole
    assert!(cut_points(&cnc_path_toolpath(svg, &s).unwrap()).iter().any(in_hole));
    s.islands = true;
    let pts = cut_points(&cnc_path_toolpath(svg, &s).unwrap());
    let bad: Vec<_> = pts.iter().filter(|p| in_hole(p)).take(5).collect();
    assert!(!pts.is_empty() && bad.is_empty(), "cut points inside the hole: {bad:?}");
    // the row through the middle of the hole is cut on both sides of it
    let row0: Vec<f64> = pts.iter().filter(|p| p.1.abs() < 1e-9).map(|p| p.0).collect();
    assert!(row0.iter().any(|&x| x > 6.6 && x < 8.0) && row0.iter().any(|&x| x < -6.6 && x > -8.0), "{row0:?}");
}
