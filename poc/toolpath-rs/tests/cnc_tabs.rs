//! Holding tabs: the tool lifts over each tab on the deep passes only.
use luban_toolpath_poc::cnc::*;

const SVG: &str = "<svg xmlns='http://www.w3.org/2000/svg' width='120' height='80' viewBox='0 0 120 80'><rect x='20' y='20' width='80' height='40' fill='none' stroke='black'/></svg>";

/// Replay the G-code: returns (cut length at each Z level) and the number of Z lifts while cutting.
fn replay(tp: &serde_json::Value) -> (std::collections::BTreeMap<i64, f64>, usize) {
    let (mut x, mut y, mut z) = (0.0f64, 0.0f64, 80.0f64);
    let mut len = std::collections::BTreeMap::new();
    let mut lifts = 0;
    for c in tp["data"].as_array().unwrap() {
        let Some(g) = c["G"].as_u64() else { continue };
        let nx = c["X"].as_f64().unwrap_or(x); let ny = c["Y"].as_f64().unwrap_or(y); let nz = c["Z"].as_f64().unwrap_or(z);
        if g == 1 {
            if nz > z && z < 0.0 && nx == x && ny == y { lifts += 1; }
            if nx != x || ny != y { *len.entry((nz * 1000.0).round() as i64).or_insert(0.0) += ((nx - x).powi(2) + (ny - y).powi(2)).sqrt(); }
        }
        x = nx; y = ny; z = nz;
    }
    (len, lifts)
}

fn run(tabs: Tabs, path_type: PathType) -> serde_json::Value {
    let s = CncPathSettings { width_mm: 120.0, height_mm: 80.0, target_depth: 3.0, step_down: 1.0, path_type, tabs, ..Default::default() };
    cnc_path_toolpath(SVG, &s).unwrap()
}

#[test]
fn tabs_lift_over_the_deep_passes_only() {
    let tp = run(Tabs { count: 4, width: 5.0, height: 1.0 }, PathType::Path);
    let (len, lifts) = replay(&tp);
    assert_eq!(lifts, 4, "one lift per tab, on the last pass only");
    let perimeter = 240.0;
    // passes at -1 and -2 are full length; at -3 the tool cuts perimeter - 4*5 and rides 4*5 at -2
    assert!((len[&-1000] - perimeter).abs() < 0.01, "{len:?}");
    assert!((len[&-3000] - (perimeter - 20.0)).abs() < 0.01, "{len:?}");
    assert!((len[&-2000] - (perimeter + 20.0)).abs() < 0.01, "{len:?}");
}

#[test]
fn no_tabs_means_the_old_output() {
    let plain = run(Tabs { count: 0, width: 5.0, height: 1.0 }, PathType::Path);
    let (_, lifts) = replay(&plain);
    assert_eq!(lifts, 0);
    assert_eq!(plain["data"], run(Tabs::default(), PathType::Path)["data"]);
}

#[test]
fn tabs_that_do_not_fit_are_reduced_and_a_too_tall_tab_is_ignored() {
    let (_, lifts) = replay(&run(Tabs { count: 100, width: 5.0, height: 1.0 }, PathType::Path));
    assert_eq!(lifts, 16, "240 mm / (3 * 5 mm) = 16 tabs fit");
    let (_, lifts) = replay(&run(Tabs { count: 4, width: 5.0, height: 3.0 }, PathType::Path));
    assert_eq!(lifts, 0, "a tab as tall as the cut depth would leave nothing to cut");
}

#[test]
fn tab_points_split_at_the_tab_edges() {
    let line = vec![(0.0, 0.0), (100.0, 0.0)];
    let pts = tab_points(&line, &Tabs { count: 2, width: 10.0, height: 1.0 });
    // tabs centred at 25 and 75: [20,30] and [70,80]
    let xs: Vec<(f64, bool)> = pts.iter().map(|(p, t)| (p.0, *t)).collect();
    assert_eq!(xs, vec![(20.0, false), (30.0, true), (70.0, false), (80.0, true), (100.0, false)]);
}

#[test]
fn tabs_work_with_outside_and_inside_rings() {
    for pt in [PathType::Outline, PathType::Inside] {
        let (_, lifts) = replay(&run(Tabs { count: 3, width: 4.0, height: 1.0 }, pt));
        assert_eq!(lifts, 3, "{pt:?}");
    }
}
