//! Differential test for raster engraving against recorded reference-engine output.
//! Hard: identical command sequence (±0.0011 mm on X/Y), identical S values, bbox. Soft: time estimate (unmodelled).
use luban_toolpath_poc::raster::*;
use serde_json::Value;

fn cmds(v: &Value) -> Vec<&Value> { v["data"].as_array().unwrap().iter().filter(|c| c.get("C").is_none()).collect() }

#[test]
fn raster_matches_reference() {
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/oracle/raster");
    let mut n = 0; let mut worst_t = 0.0f64; let mut fails: Vec<String> = vec![];
    for e in std::fs::read_dir(dir).unwrap() {
        let path = e.unwrap().path();
        let name = path.file_name().unwrap().to_str().unwrap().to_string();
        let Some(stem) = name.strip_suffix(".case.json") else { continue };
        let case: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        let exp: Value = serde_json::from_str(&std::fs::read_to_string(format!("{dir}/{stem}.expected.json")).unwrap()).unwrap();
        let img = image::open(format!("{dir}/{stem}.png")).unwrap();
        let s = RasterSettings {
            width_mm: case["w"].as_f64().unwrap(), height_mm: case["h"].as_f64().unwrap(), fill_interval: 0.14,
            mode: if case["mode"] == "bw" { Mode::Bw } else { Mode::Greyscale },
            grey: match case["grey"].as_str().unwrap() { "Luma" => GreyConv::Luma, "Luminance" => GreyConv::Luminance, _ => GreyConv::Luster },
            invert: case["invert"].as_bool().unwrap(), bw_threshold: case["thr"].as_f64().unwrap(),
            algorithm: case["algo"].as_str().unwrap().into(), work_speed: 2500.0, jog_speed: 2500.0, power_percent: 60.0,
        };
        let got = raster_toolpath(&img, &s).unwrap();
        let r = std::panic::catch_unwind(|| check(stem, &got, &exp));
        if let Err(e) = r { fails.push(format!("{stem}: {}", e.downcast_ref::<String>().cloned().unwrap_or_default())); continue; }
        let (tg, te) = (got["estimatedTime"].as_f64().unwrap(), exp["estimatedTime"].as_f64().unwrap());
        let rel = (tg - te).abs() / te.max(1e-9); worst_t = worst_t.max(rel);
        eprintln!("{stem}: time {tg} vs {te} ({:.2}%)", rel * 100.0);
        n += 1;
    }
    assert!(fails.is_empty(), "failing cases:\n{}", fails.join("\n"));
    assert!(n >= 20, "only {n} raster cases");
    eprintln!("raster cases: {n}, worst time error {:.2}%", worst_t * 100.0);
    // Time is NOT modelled (the reference clearly includes acceleration effects; see README). Only a sanity bound.
    assert!(worst_t < 0.5, "time estimate off by {:.2}%", worst_t * 100.0);
}

fn check(stem: &str, got: &Value, exp: &Value) {
        let (a, b) = (cmds(got), cmds(exp));
        assert_eq!(a.len(), b.len(), "{stem}: command count");
        for (i, (x, y)) in a.iter().zip(b.iter()).enumerate() {
            let (xo, yo) = (x.as_object().unwrap(), y.as_object().unwrap());
            assert_eq!(xo.keys().collect::<Vec<_>>().len(), yo.keys().collect::<Vec<_>>().len(), "{stem} cmd {i}: keys {x} vs {y}");
            for (k, v) in yo {
                let g = xo.get(k).unwrap_or_else(|| panic!("{stem} cmd {i}: missing {k}: {x} vs {y}"));
                let (gv, ev) = (g.as_f64().unwrap(), v.as_f64().unwrap());
                let tol = if k == "X" || k == "Y" { 0.0011 } else { 1e-9 };
                assert!((gv - ev).abs() <= tol, "{stem} cmd {i}: {k} {gv} vs {ev}");
            }
        }
        for (p, q) in [("min", "x"), ("min", "y"), ("max", "x"), ("max", "y")] {
            let (g, e) = (got["boundingBox"][p][q].as_f64().unwrap(), exp["boundingBox"][p][q].as_f64().unwrap());
            assert!((g - e).abs() < 0.0011, "{stem}: bbox {p}.{q} {g} vs {e}");
        }
}
