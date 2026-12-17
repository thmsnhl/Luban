//! G-code text stage: toolpath JSON -> G-code lines, multi-pass handling and the file header.
//!
//! This is a port of Luban's own `GcodeGenerator.js` (`parseAsLaser`, `parseAsCNC`, `parseAsGrblLaser`, the multi-pass helpers)
//! and of the header block in `generateGcode.js`. The port is checked against the real JS on 72 jobs
//! (`oracle/gcode/gen.py`, `tests/gcode_oracle.rs`).
//! Two JavaScript behaviours matter and are reproduced: `Number.prototype.toFixed(2)` (ties round away from zero, `-0` prints as
//! `0.00`) for X/Y/Z/B, and `String(number)` (integers without a decimal point) for every other word.
use serde_json::{Map, Value};

/// `Number.prototype.toFixed(digits)` for finite numbers below 1e21.
pub fn to_fixed(v: f64, digits: usize) -> String {
    if v == 0.0 { return format!("{:.*}", digits, 0.0); }
    let neg = v < 0.0;
    let a = v.abs();
    // exact decimal expansion; a tie is a '5' followed only by zeros
    let long = format!("{:.*}", digits + 60, a);
    let (int_frac, rest) = long.split_at(long.len() - 60);
    let tie = rest.starts_with('5') && rest[1..].bytes().all(|b| b == b'0');
    let mut s = if tie {
        // round half up (away from zero)
        let scaled = (a * 10f64.powi(digits as i32)).floor() + 1.0;
        let t = format!("{:.0}", scaled);
        let t = format!("{:0>w$}", t, w = digits + 1);
        let (i, f) = t.split_at(t.len() - digits);
        if digits == 0 { i.to_string() } else { format!("{i}.{f}") }
    } else { format!("{:.*}", digits, a) };
    let _ = int_frac;
    if neg { s.insert(0, '-'); }
    s
}

/// `String(number)` for the values G-code words carry.
pub fn js_num(v: f64) -> String {
    let a = v.abs();
    if a != 0.0 && (a < 1e-6 || a >= 1e21) {
        let s = format!("{v:e}"); // 1e-7, 1.5e21
        return if s.contains("e-") { s } else { s.replace('e', "e+") };
    }
    if v == v.trunc() && a < 1e21 { format!("{}", v as i64) } else { format!("{v}") }
}

fn value_to_js(v: &Value) -> String {
    match v { Value::Number(n) => js_num(n.as_f64().unwrap_or(0.0)), Value::String(s) => s.clone(), other => other.to_string() }
}

fn num(v: &Value) -> Option<f64> { v.as_f64() }

/// Laser (Marlin) and CNC lines: identical formatting rules in the JS.
pub fn parse_lines(tp: &Value, cfg: &Map<String, Value>) -> Vec<String> {
    let pos_x = tp.get("positionX").and_then(num).unwrap_or(0.0);
    let pos_y = tp.get("positionY").and_then(num).unwrap_or(0.0);
    let rot_b = tp.get("rotationB").and_then(num).unwrap_or(0.0);
    let mut lines = vec![];
    for item in tp["data"].as_array().cloned().unwrap_or_default() {
        let mut cmds: Vec<String> = vec![];
        let mut comment: Option<String> = None;
        for (key, val) in item.as_object().unwrap() {
            if key == "C" || key == "N" { comment = val.as_str().map(|s| s.to_string()).filter(|s| !s.is_empty()); continue; }
            if let Some(name) = val.as_str() { if let Some(c) = cfg.get(name) { cmds.push(format!("{key}{}", value_to_js(c))); continue; } }
            let mut value = num(val).unwrap_or(0.0);
            if key == "X" && pos_x != 0.0 { value += pos_x; }
            else if key == "Y" && pos_y != 0.0 { value += pos_y; }
            else if key == "B" && rot_b != 0.0 { value += rot_b; }
            if matches!(key.as_str(), "X" | "Y" | "Z" | "B") { cmds.push(format!("{key}{}", to_fixed(value, 2))); } else { cmds.push(format!("{key}{}", js_num(value))); }
        }
        let mut line = cmds.join(" ");
        if let Some(c) = comment { line.push_str(&c); }
        lines.push(line);
    }
    lines
}

fn cfg_f(cfg: &Map<String, Value>, k: &str) -> f64 { cfg.get(k).and_then(num).unwrap_or(0.0) }
fn cfg_b(cfg: &Map<String, Value>, k: &str) -> bool { cfg.get(k).map(|v| v.as_bool().unwrap_or_else(|| v.as_f64().map_or(false, |n| n != 0.0))).unwrap_or(false) }

/// Laser multi-pass wrapper (`processGcodeMultiPass`).
pub fn multi_pass(lines: Vec<String>, cfg: &Map<String, Value>) -> Vec<String> {
    let path_type = cfg.get("pathType").and_then(|v| v.as_str()).unwrap_or("");
    let offset = cfg_f(cfg, "initialHeightOffset");
    let (passes, depth) = (cfg_f(cfg, "multiPasses"), cfg_f(cfg, "multiPassDepth"));
    let mut out: Vec<String> = vec![];
    if path_type == "path" && offset != 0.0 { out.push("G91".into()); out.push(format!("G0 Z{} F150", js_num(offset))); out.push("G90".into()); }
    if cfg_b(cfg, "multiPassEnabled") && passes > 0.0 {
        for i in 0..passes as usize {
            out.push(format!("; Laser multi-pass, pass {} with Z = {}", i + 1, js_num(-(i as f64) * depth)));
            if i != 0 { out.push("; Laser multi-pass: dropping z".into()); out.push("G91".into()); out.push(format!("G0 Z-{} F150", js_num(depth))); out.push("G90".into()); }
            out.extend(lines.iter().cloned());
        }
        out.push("G91".into()); out.push(format!("G0 Z{} F150", js_num(depth * (passes - 1.0) - offset))); out.push("G90".into());
    } else { out.extend(lines); }
    out
}

fn fixed3(n: f64) -> f64 { to_fixed(n, 3).parse().unwrap() }

/// GRBL laser lines (`parseAsGrblLaser` + `processGcodeGrblMultiPass`).
pub fn parse_grbl_laser(tp: &Value, cfg: &Map<String, Value>) -> Vec<String> {
    let pos_x = tp.get("positionX").and_then(num).unwrap_or(0.0);
    let pos_y = tp.get("positionY").and_then(num).unwrap_or(0.0);
    let rot_b = tp.get("rotationB").and_then(num).unwrap_or(0.0);
    let mut lines = vec![];
    for item in tp["data"].as_array().cloned().unwrap_or_default() {
        let g = item.get("G").and_then(num); let m = item.get("M").and_then(num);
        let f = |k: &str| item.get(k).and_then(num);
        let mut line = String::new();
        if let Some(g) = g {
            line = format!("G{} ", js_num(g));
            if [0.0, 1.0, 2.0, 3.0, 92.0].contains(&g) {
                if let Some(x) = f("X") { line += &format!("X{}", js_num(fixed3(x + pos_x))); }
                if let Some(y) = f("Y") { line += &format!("Y{}", js_num(fixed3(y + pos_y))); }
                if let Some(b) = f("B") { line += &format!("B{}", js_num(fixed3(b + rot_b))); }
                if let Some(v) = f("F") { line += &format!("F{}", js_num(fixed3(v))); }
                if let Some(s) = f("S") { line += &format!("S{}", js_num(fixed3(s * 1000.0 / 255.0))); }
            } else if g == 4.0 {
                if let Some(p) = f("P") { line += &format!("P{}", js_num(fixed3(p) / 1000.0)); }
                if let Some(s) = f("S") { line += &format!("P{}", js_num(fixed3(s))); }
            }
        } else if let Some(m) = m {
            line = format!("M{} ", js_num(m));
            if [3.0, 4.0, 5.0].contains(&m) {
                if let Some(s) = f("S") { line += &format!("S{}", js_num(fixed3(s * 1000.0 / 255.0))); }
                else if let Some(p) = f("P") { line += &format!("S{}", js_num(fixed3(p * 10.0))); }
            } else if m == 2000.0 {
                if let Some(w) = f("W") { line += &format!("W{}", js_num(w)); }
                if let Some(l) = f("L") { line += &format!("L{}", js_num(l)); }
                if let Some(p) = f("P") { line += &format!("P{}", js_num(p)); }
            }
        }
        if let Some(c) = item.get("C").and_then(|c| c.as_str()) { line += c; }
        lines.push(line);
    }
    let (passes, depth) = (cfg_f(cfg, "multiPasses"), cfg_f(cfg, "multiPassDepth"));
    if cfg_b(cfg, "multiPassEnabled") && passes > 0.0 {
        let mut out = vec![];
        for i in 0..passes as usize {
            out.push(format!("; Laser multi-pass, pass {} with Z = {}", i + 1, js_num(-(i as f64) * depth)));
            if i != 0 { out.push("; Laser multi-pass: dropping z".into()); out.push("G91".into()); out.push("G90".into()); }
            out.extend(lines.iter().cloned());
        }
        out.push("G91".into()); out.push("G90".into());
        out
    } else { lines }
}

#[derive(Clone, Debug)]
pub struct Job {
    pub head_type: String, // "laser" | "cnc"
    pub tool_head: String,
    pub series: String,
    pub grbl: bool,
    pub work_size: (f64, f64),
    pub origin: String,
    pub thumbnail: Option<String>,
    /// Lines written after `;Header End` (Luban writes its version, the date and an empty line).
    pub trailer: Vec<String>,
}

/// One toolpath to a complete file (header + body).
pub fn build_gcode(tp: &Value, cfg: &Map<String, Value>, job: &Job) -> String {
    let lines = if job.head_type == "laser" {
        if job.grbl { parse_grbl_laser(tp, cfg) } else { multi_pass(parse_lines(tp, cfg), cfg) }
    } else { parse_lines(tp, cfg) };
    build_gcode_with_body(tp, cfg, job, lines)
}

/// Header plus a body that was already made: used when several toolpaths (laser layers with their own power, speed and
/// passes) are joined into one file. `tp` supplies the header values (bounding box, time), `cfg` the speed and power shown.
pub fn build_gcode_with_body(tp: &Value, cfg: &Map<String, Value>, job: &Job, lines: Vec<String>) -> String {
    let pos = |k: &str| tp.get(k).and_then(num).unwrap_or(0.0);
    let (px, py, rb) = (pos("positionX"), pos("positionY"), pos("rotationB"));
    let bb = |m: &str, a: &str| tp["boundingBox"][m][a].as_f64().unwrap_or(0.0);
    let (max_x, min_x, max_y, min_y) = (bb("max", "x") + px, bb("min", "x") + px, bb("max", "y") + py, bb("min", "y") + py);
    let (max_b, min_b) = (bb("max", "b") + rb, bb("min", "b") + rb);
    let est = tp["estimatedTime"].as_f64().unwrap_or(0.0) * if cfg_b(cfg, "multiPassEnabled") { cfg_f(cfg, "multiPasses") } else { 1.0 };
    let render = if cfg.get("movementMode").and_then(|v| v.as_str()) == Some("greyscale-dot") { "point" } else { "line" };
    let fixed = cfg_b(cfg, "fixedPowerEnabled");
    let max_power = (if fixed { cfg_f(cfg, "fixedPower") } else { 100.0 }) / 100.0 * if job.grbl { 1000.0 } else { 255.0 };
    let power = if fixed { cfg_f(cfg, "fixedPower") } else { 0.0 };
    let b = |k: &str| tp.get(k).map(|v| match v { Value::Bool(b) => b.to_string(), o => value_to_js(o) }).unwrap_or_else(|| "undefined".into());
    let mut head = format!(";Header Start\n;header_type: {}\n;tool_head: {}\n;machine: {}\n;gcode_flavor: {}\n;renderMethod: {}\n;max_power: {}\n;file_total_lines: FILETOTALLINES\n;estimated_time(s): {}\n;is_rotate: {}\n;diameter: {}\n;max_x(mm): {}\n;max_y(mm): {}\n;max_z(mm): {}\n;max_b(mm): {}\n;min_x(mm): {}\n;min_y(mm): {}\n;min_b(mm): {}\n;min_z(mm): {}\n;work_speed(mm/minute): {}\n;jog_speed(mm/minute): {}\n;power(%): {}\n;work_size_x: {}\n;work_size_y: {}\n;origin: {}\n",
        job.head_type, job.tool_head, job.series, if job.grbl { "grbl" } else { "marlin" }, render, js_num_f(max_power), js_num_f(est), b("isRotate"), b("diameter"),
        js_num_f(max_x), js_num_f(max_y), js_num_f(bb("max", "z")), js_num_f(max_b), js_num_f(min_x), js_num_f(min_y), js_num_f(min_b), js_num_f(bb("min", "z")),
        js_num_f(cfg_f(cfg, "workSpeed")), js_num_f(cfg_f(cfg, "jogSpeed")), js_num_f(power), js_num_f(job.work_size.0), js_num_f(job.work_size.1), job.origin);
    let mut hg: Vec<String> = vec![];
    if let Some(t) = &job.thumbnail { hg.push(format!(";thumbnail: {t}")); }
    hg.push(";Header End".into());
    hg.extend(job.trailer.iter().cloned());
    head.push_str(&hg.join("\n"));
    let total = lines.len() + head.split('\n').count() - 1;
    let head = head.replace("FILETOTALLINES", &total.to_string());
    format!("{head}\n{}", lines.join("\n"))
}

fn js_num_f(v: f64) -> String { js_num(v) }
