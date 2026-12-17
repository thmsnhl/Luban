//! The G-code text stage against Luban's own JavaScript (`oracle/gcode/gen.py` records its output).
use luban_toolpath_poc::gcode::*;
use serde_json::Value;

#[test]
fn gcode_matches_luban_js() {
    let root = concat!(env!("CARGO_MANIFEST_DIR"), "/oracle");
    let items: Vec<Value> = serde_json::from_str(&std::fs::read_to_string(format!("{root}/gcode/manifest.json")).unwrap()).unwrap();
    let mut fails = vec![];
    for it in &items {
        let name = it["name"].as_str().unwrap();
        let mut tp: Value = serde_json::from_str(&std::fs::read_to_string(format!("{root}/{}", it["input"].as_str().unwrap())).unwrap()).unwrap();
        for k in ["positionX", "positionY", "rotationB"] { tp[k] = it[k].clone(); }
        let job = Job { head_type: it["headType"].as_str().unwrap().into(), tool_head: it["toolHead"].as_str().unwrap().into(), series: it["series"].as_str().unwrap().into(),
            grbl: it["flavor"] == "grbl", work_size: (it["size"]["x"].as_f64().unwrap(), it["size"]["y"].as_f64().unwrap()), origin: it["origin"].as_str().unwrap().into(),
            thumbnail: it["thumbnail"].as_str().map(|s| s.to_string()), trailer: vec![";v".into(), ";d".into(), "".into()] };
        let got = build_gcode(&tp, it["gcodeConfig"].as_object().unwrap(), &job);
        // the three trailer lines exist in Luban's file too; the recorded text leaves them out
        let got = got.replacen("\n;v\n;d\n\n", "\n", 1);
        let exp = std::fs::read_to_string(format!("{root}/gcode/expected/{name}.txt")).unwrap();
        if got != exp {
            let (g, e): (Vec<&str>, Vec<&str>) = (got.lines().collect(), exp.lines().collect());
            let i = (0..g.len().max(e.len())).find(|&i| g.get(i) != e.get(i)).unwrap();
            fails.push(format!("{name}: line {}: {:?} vs {:?}", i + 1, g.get(i), e.get(i)));
        }
    }
    assert!(fails.is_empty(), "{} of {} differ:\n{}", fails.len(), items.len(), fails.join("\n"));
    assert!(items.len() >= 70);
}

#[test]
fn to_fixed_and_number_text_match_javascript() {
    let rows: Vec<Vec<Value>> = serde_json::from_str(&std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/oracle/gcode/tofixed.json")).unwrap()).unwrap();
    for r in rows {
        let x = r[0].as_f64().unwrap();
        assert_eq!(to_fixed(x, 2), r[1].as_str().unwrap(), "toFixed(2) of {x}");
        assert_eq!(js_num(x), r[2].as_str().unwrap(), "String({x})");
    }
}
