//! Checks against exact geometry, independent of the reference engine.

use luban_toolpath_poc::{polylines, LaserVectorSettings};

#[test]
fn circle_flattening_stays_on_the_true_circle() {
    // A circle approximated by four cubic Beziers deviates from a true circle by at most 0.027% of r.
    let svg = r#"<svg xmlns="http://www.w3.org/2000/svg" width="20mm" height="20mm" viewBox="0 0 20 20"><path d="M20,10 C20,15.5228 15.5228,20 10,20 C4.4772,20 0,15.5228 0,10 C0,4.4772 4.4772,0 10,0 C15.5228,0 20,4.4772 20,10 Z" fill="none" stroke="black"/></svg>"#;
    let s = LaserVectorSettings { width_mm: 20.0, height_mm: 20.0, ..Default::default() };
    let lines = polylines(svg, &s).unwrap();
    assert_eq!(lines.len(), 1);
    // Vertices lie on the Bezier circle (|r-10| <= 0.003); chords sag at most tolerance (0.0025) inside it.
    let worst_vertex = lines[0].points.iter().map(|p| (p.0.hypot(p.1) - 10.0).abs()).fold(0.0, f64::max);
    assert!(worst_vertex <= 0.004, "vertex off the circle by {worst_vertex}");
    let worst_chord_mid = lines[0].points.windows(2)
        .map(|w| ((w[0].0 + w[1].0) / 2.0).hypot((w[0].1 + w[1].1) / 2.0))
        .fold(f64::MAX, f64::min);
    assert!(10.0 - worst_chord_mid <= 0.0075, "chord sags {} mm", 10.0 - worst_chord_mid);
}

#[test]
fn centred_y_up_millimetres() {
    let svg = r#"<svg xmlns="http://www.w3.org/2000/svg" width="20mm" height="20mm" viewBox="0 0 20 20"><path d="M2,2 L8,2 L8,6 L2,6 Z" fill="none" stroke="black"/></svg>"#;
    let s = LaserVectorSettings { width_mm: 20.0, height_mm: 20.0, ..Default::default() };
    let l = &polylines(svg, &s).unwrap()[0];
    assert_eq!(l.points[0], (-8.0, 8.0)); // (2,2) in a 20x20 canvas -> (-8, +8), Y flipped
    assert_eq!(l.points.last(), l.points.first()); // closed path returns to its start
}
