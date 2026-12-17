//! Differential test for CNC path-mode toolpaths against recorded reference-engine output.
use luban_toolpath_poc::cnc::*;
use serde_json::Value;

fn cmds(v: &Value) -> Vec<&Value> { v["data"].as_array().unwrap().iter().filter(|c| c.get("C").is_none()).collect() }

#[test]
fn cnc_path_matches_reference() {
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/oracle/cnc");
    let (mut n, mut worst_t, mut fails) = (0, 0.0f64, vec![]);
    for e in std::fs::read_dir(dir).unwrap() {
        let path = e.unwrap().path();
        let name = path.file_name().unwrap().to_str().unwrap().to_string();
        let Some(stem) = name.strip_suffix(".case.json") else { continue };
        let case: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        let exp: Value = serde_json::from_str(&std::fs::read_to_string(format!("{dir}/{stem}.expected.json")).unwrap()).unwrap();
        let svg = std::fs::read_to_string(format!("{dir}/{stem}.svg")).unwrap();
        let g = &case["gcode"]; let f = |k: &str| g[k].as_f64().unwrap();
        let s = CncPathSettings { width_mm: case["width"].as_f64().unwrap(), height_mm: case["height"].as_f64().unwrap(), target_depth: f("targetDepth"),
            step_down: f("stepDown"), safety_height: f("safetyHeight"), stop_height: f("stopHeight"), jog_speed: f("jogSpeed"), work_speed: f("workSpeed"), plunge_speed: f("plungeSpeed") };
        let got = cnc_path_toolpath(&svg, &s).unwrap();
        let r = std::panic::catch_unwind(|| check(stem, &got, &exp));
        if let Err(e) = r { fails.push(format!("{stem}: {}", e.downcast_ref::<String>().cloned().unwrap_or_default())); continue; }
        let (tg, te) = (got["estimatedTime"].as_f64().unwrap(), exp["estimatedTime"].as_f64().unwrap());
        let rel = (tg - te).abs() / te; worst_t = worst_t.max(rel);
        eprintln!("{stem}: time {tg} vs {te} ({:.1}%)", rel * 100.0);
        n += 1;
    }
    assert!(fails.is_empty(), "failing cases:\n{}", fails.join("\n"));
    assert!(n >= 24, "only {n} cnc cases");
    assert!(worst_t < 0.06, "time model off by {:.1}%", worst_t * 100.0);
    eprintln!("cnc cases: {n}, worst time error {:.1}%", worst_t * 100.0);
}

fn check(stem: &str, got: &Value, exp: &Value) {
    let (a, b) = (cmds(got), cmds(exp));
    assert_eq!(a.len(), b.len(), "{stem}: command count");
    for (i, (x, y)) in a.iter().zip(b.iter()).enumerate() {
        let (xo, yo) = (x.as_object().unwrap(), y.as_object().unwrap());
        assert_eq!(xo.len(), yo.len(), "{stem} cmd {i}: {x} vs {y}");
        for (k, v) in yo {
            let g = xo.get(k).unwrap_or_else(|| panic!("{stem} cmd {i}: missing {k}: {x} vs {y}"));
            let (gv, ev) = (g.as_f64().unwrap(), v.as_f64().unwrap());
            let tol = if k == "X" || k == "Y" || k == "Z" { 0.0011 } else { 1e-9 };
            assert!((gv - ev).abs() <= tol, "{stem} cmd {i}: {k} {gv} vs {ev}");
        }
    }
    for (p, q) in [("min", "x"), ("min", "y"), ("min", "z"), ("max", "x"), ("max", "y"), ("max", "z")] {
        let (g, e) = (got["boundingBox"][p][q].as_f64().unwrap(), exp["boundingBox"][p][q].as_f64().unwrap());
        assert!((g - e).abs() < 0.0011, "{stem}: bbox {p}.{q} {g} vs {e}");
    }
}
