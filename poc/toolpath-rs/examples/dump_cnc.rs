use luban_toolpath_poc::cnc::*;
fn main() {
    let a: Vec<String> = std::env::args().collect();
    let dir = "oracle/cnc"; let stem = &a[1];
    let case: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(format!("{dir}/{stem}.case.json")).unwrap()).unwrap();
    let svg = std::fs::read_to_string(format!("{dir}/{stem}.svg")).unwrap();
    let g = &case["gcode"]; let f = |k: &str| g[k].as_f64().unwrap();
    let s = CncPathSettings { width_mm: case["width"].as_f64().unwrap(), height_mm: case["height"].as_f64().unwrap(), target_depth: f("targetDepth"), step_down: f("stepDown"), safety_height: f("safetyHeight"), stop_height: f("stopHeight"), jog_speed: f("jogSpeed"), work_speed: f("workSpeed"), plunge_speed: f("plungeSpeed"),
        path_type: match g["pathType"].as_str().unwrap() { "outline" => PathType::Outline, "pocket" => PathType::Pocket, _ => PathType::Path }, step_over: f("stepOver"), tool_diameter: case.get("toolDiameter").and_then(|v| v.as_f64()).unwrap_or(3.175), ..Default::default() };
    let o = cnc_path_toolpath(&svg, &s).unwrap();
    for c in o["data"].as_array().unwrap() { if c.get("C").is_none() { println!("{}", c); } }
}
