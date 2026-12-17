//! Laser mode: the form, the plan (what the laser does) for a vector drawing or an image, and the G-code file.
//! No UI in here, so it can be tested on its own.
use luban_toolpath_poc::gcode::{build_gcode, Job};
use luban_toolpath_poc::raster::{raster_toolpath, burn_bitmap, GreyConv, Mode, RasterSettings};
use luban_toolpath_poc::{laser_vector_toolpath, LaserVectorSettings};
use serde_json::{json, Value};

pub type Pt = (f64, f64);
pub type Seg = (Pt, Pt);

/// Field order (the last six belong to laser layers 2 and 3, power, speed, passes each): power, speed, passes, focus step per pass, line interval, threshold, image width, centre X, centre Y, hatch angle.
pub const NAMES: [&str; 17] = ["Leistung", "Geschwindigkeit", "Durchgänge", "Fokus je Durchgang", "Linienabstand", "Schwellwert", "Bildbreite", "Mitte X", "Mitte Y", "Winkel", "Rasterweite", "Leistung Ebene 2", "Geschwindigkeit Ebene 2", "Durchgänge Ebene 2", "Leistung Ebene 3", "Geschwindigkeit Ebene 3", "Durchgänge Ebene 3"];
pub type Errs = [Option<String>; 17];

/// The three laser modes: burn along lines, fill closed shapes with parallel lines, engrave an image.
pub const LINE: i32 = 0;
pub const FILL: i32 = 1;
pub const IMAGE: i32 = 2;

/// Beds and limits of the Snapmaker 2.0 A350 with the 10 W laser.
pub const BED: (f64, f64) = (320.0, 350.0);
pub const MAX_CELLS: f64 = 25_000_000.0;

#[derive(Clone, Debug)]
pub struct LForm {
    /// [`LINE`], [`FILL`] or [`IMAGE`]
    pub mode: i32,
    /// 0 = black and white, 1 = greyscale (dithered), 2 = halftone (dot screen)
    pub img_mode: i32,
    /// 0 = dark burns, 1 = light burns
    pub invert: i32,
    pub v: [String; 17],
    /// Which laser layers (1 to 3) hold shapes; only they show and check their fields.
    pub layers_used: [bool; 3],
}

#[derive(Clone, Debug, PartialEq)]
pub struct LParams {
    pub power: f64, pub speed: f64, pub passes: usize, pub pass_depth: f64,
    pub interval: f64, pub threshold: f64, pub width: f64, pub x: f64, pub y: f64, pub angle: f64, pub cell: f64,
    /// Layers 2 and 3: (power %, speed mm/min, passes)
    pub layers: [(f64, f64, usize); 2],
}

fn num(s: &str, min: f64, max: f64, unit: &str) -> Result<f64, String> {
    let v: f64 = s.trim().replace(',', ".").parse().map_err(|_| "keine Zahl".to_string())?;
    if !v.is_finite() { return Err("keine Zahl".into()); }
    if v < min || v > max { return Err(format!("zwischen {min} und {max}{unit}")); }
    Ok(v)
}
fn whole(s: &str, min: usize, max: usize) -> Result<usize, String> {
    let v: usize = s.trim().parse().map_err(|_| format!("ganze Zahl von {min} bis {max}"))?;
    if v < min || v > max { Err(format!("ganze Zahl von {min} bis {max}")) } else { Ok(v) }
}

/// Which fields apply: the line interval for fill and image, the hatch angle only for fill, width and position only for
/// an image, the threshold only for black and white, the focus step only with more than one pass.
pub fn visible(mode: i32, img_mode: i32, many_passes: bool, used: [bool; 3]) -> [bool; 17] {
    let l = |k: usize| mode == LINE && used[k];
    [true, true, true, many_passes, mode != LINE, mode == IMAGE && img_mode == 0, mode == IMAGE, mode == IMAGE, mode == IMAGE, mode == FILL, mode == IMAGE && img_mode == 2, l(1), l(1), l(1), l(2), l(2), l(2)]
}

pub fn validate(f: &LForm) -> Result<LParams, Errs> {
    let vis = visible(f.mode, f.img_mode, whole(&f.v[2], 1, 20).map_or(false, |n| n > 1), f.layers_used);
    let mut e: Errs = Default::default();
    let mut v = |i: usize, r: Result<f64, String>, d: f64| -> f64 { match r { Ok(x) => x, Err(m) => { if vis[i] { e[i] = Some(m); } d } } };
    let power = v(0, num(&f.v[0], 1.0, 100.0, " %"), 0.0);
    let speed = v(1, num(&f.v[1], 10.0, 6000.0, " mm/min"), 0.0);
    let passes = v(2, whole(&f.v[2], 1, 20).map(|n| n as f64), 1.0) as usize;
    let pass_depth = v(3, num(&f.v[3], 0.0, 10.0, " mm"), 0.0);
    let interval = v(4, num(&f.v[4], 0.05, 1.0, " mm"), 0.1);
    let threshold = v(5, num(&f.v[5], 0.0, 255.0, ""), 128.0);
    let width = v(6, num(&f.v[6], 1.0, BED.0, " mm"), 10.0);
    let x = v(7, num(&f.v[7], -400.0, 400.0, " mm"), 0.0);
    let y = v(8, num(&f.v[8], -400.0, 400.0, " mm"), 0.0);
    let angle = v(9, num(&f.v[9], 0.0, 179.0, "°"), 0.0);
    let cell = v(10, num(&f.v[10], 0.2, 10.0, " mm"), 1.0);
    let mut layers = [(0.0, 0.0, 1usize); 2];
    for k in 0..2 {
        let b = 11 + 3 * k;
        layers[k] = (v(b, num(&f.v[b], 1.0, 100.0, " %"), 0.0), v(b + 1, num(&f.v[b + 1], 10.0, 6000.0, " mm/min"), 0.0), v(b + 2, whole(&f.v[b + 2], 1, 20).map(|n| n as f64), 1.0) as usize);
    }
    if vis[10] && e[10].is_none() && e[4].is_none() && cell < 2.0 * interval { e[10] = Some("mindestens doppelt so groß wie der Linienabstand".into()); }
    if e.iter().any(|x| x.is_some()) { return Err(e); }
    Ok(LParams { power, speed, passes, pass_depth, interval, threshold, width, x, y, angle, cell, layers })
}

/// A bitmap of what an image burns, placed on the canvas. Row 0 is the top of the image.
#[derive(Clone, Debug)]
pub struct Bitmap { pub burn: Vec<bool>, pub nx: usize, pub ny: usize, pub rect: (f64, f64, f64, f64) }

#[derive(Clone, Debug)]
pub struct LaserPlan { pub tp: Value, pub cuts: Vec<Seg>, pub rapids: Vec<Seg>, pub bitmap: Option<Bitmap>, pub seconds: f64, pub rows: usize,
    /// Several layers with their own power, speed and passes: one toolpath each, in layer order. Empty for a single toolpath.
    pub parts: Vec<Part> }

/// One layer of a layered job.
#[derive(Clone, Debug)]
pub struct Part { pub layer: usize, pub tp: Value, pub power: f64, pub speed: f64, pub passes: usize }

/// The moves of a laser toolpath: G1 with the laser on are burns, G0 and G1 with S0 are travel.
pub fn segments(tp: &Value) -> (Vec<Seg>, Vec<Seg>) {
    let (mut x, mut y, mut s) = (0.0f64, 0.0f64, 0.0f64);
    let (mut cuts, mut rapids) = (vec![], vec![]);
    for c in tp["data"].as_array().into_iter().flatten() {
        let Some(g) = c.get("G").and_then(|g| g.as_u64()) else { continue };
        if g != 0 && g != 1 { continue; }
        if let Some(v) = c.get("S").and_then(|v| v.as_f64()) { s = v; }
        let nx = c.get("X").and_then(|v| v.as_f64()).unwrap_or(x);
        let ny = c.get("Y").and_then(|v| v.as_f64()).unwrap_or(y);
        if nx != x || ny != y {
            if g == 1 && s > 0.0 { cuts.push(((x, y), (nx, ny))); } else { rapids.push(((x, y), (nx, ny))); }
        }
        x = nx; y = ny;
    }
    (cuts, rapids)
}

fn passes_time(tp: &Value, p: &LParams) -> f64 { tp["estimatedTime"].as_f64().unwrap_or(0.0) * p.passes as f64 }

/// Vector mode: burn along every line of the drawing.
pub fn plan_vector(svg: &str, size: Pt, p: &LParams) -> Result<LaserPlan, String> {
    let s = LaserVectorSettings { width_mm: size.0, height_mm: size.1, work_speed: p.speed, fixed_power_percent: p.power, ..Default::default() };
    let tp = laser_vector_toolpath(svg, &s).map_err(|e| format!("{e:?}"))?;
    let (cuts, rapids) = segments(&tp);
    if cuts.is_empty() { return Err("Keine Linien zum Brennen gefunden".into()); }
    let seconds = passes_time(&tp, p);
    Ok(LaserPlan { tp, cuts, rapids, bitmap: None, seconds, rows: 0, parts: vec![] })
}

/// Line mode with several layers: `svgs` holds one SVG per used layer (layer number 0 to 2). Layer 0 takes the main
/// fields, layers 1 and 2 their own power, speed and passes. The layers run in order, each as its own toolpath.
pub fn plan_layers(svgs: &[(usize, String)], size: Pt, p: &LParams) -> Result<LaserPlan, String> {
    let mut parts = vec![];
    let (mut cuts, mut rapids, mut seconds) = (vec![], vec![], 0.0);
    for (layer, svg) in svgs {
        let mut q = p.clone();
        if *layer > 0 { let (pw, sp, ps) = p.layers[layer - 1]; q.power = pw; q.speed = sp; q.passes = ps; }
        let plan = plan_vector(svg, size, &q).map_err(|e| format!("Ebene {}: {e}", layer + 1))?;
        cuts.extend(plan.cuts); rapids.extend(plan.rapids); seconds += plan.seconds;
        parts.push(Part { layer: *layer, tp: plan.tp, power: q.power, speed: q.speed, passes: q.passes });
    }
    if parts.is_empty() { return Err("Keine Linien zum Brennen gefunden".into()); }
    // header values: bounding box of all layers, total time (the passes are already in it)
    let mut tp = parts[0].tp.clone();
    for k in ["x", "y"] {
        for part in &parts {
            for (m, pick) in [("min", f64::min as fn(f64, f64) -> f64), ("max", f64::max)] {
                let v = pick(tp["boundingBox"][m][k].as_f64().unwrap_or(0.0), part.tp["boundingBox"][m][k].as_f64().unwrap_or(0.0));
                tp["boundingBox"][m][k] = json!(v);
            }
        }
    }
    tp["estimatedTime"] = json!(seconds);
    Ok(LaserPlan { tp, cuts, rapids, bitmap: None, seconds, rows: 0, parts })
}

/// Parallel hatch lines inside closed shapes. `shapes` holds the rings of each shape; inside a shape the even-odd rule
/// decides, so holes stay empty, and the shapes are merged so overlapping ones are not burnt twice. The lines run at
/// `angle` degrees (0 = along X), `interval` mm apart, and alternate direction row by row (boustrophedon).
pub fn hatch(shapes: &[Vec<Vec<Pt>>], interval: f64, angle: f64) -> Result<Vec<Seg>, String> {
    let (sa, ca) = (-angle).to_radians().sin_cos(); // rotate the drawing so the lines run along X, rotate the result back
    let rot = |p: Pt, s: f64, c: f64| (p.0 * c - p.1 * s, p.0 * s + p.1 * c);
    let rings: Vec<Vec<Vec<Pt>>> = shapes.iter().map(|sh| sh.iter().map(|r| r.iter().map(|&p| rot(p, sa, ca)).collect()).collect()).collect();
    let (mut y0, mut y1) = (f64::MAX, f64::MIN);
    for r in rings.iter().flatten().flatten() { y0 = y0.min(r.1); y1 = y1.max(r.1); }
    if y1 <= y0 { return Err("Keine geschlossenen Formen zum Füllen".into()); }
    let n = ((y1 - y0) / interval).ceil() as usize;
    if n > 40_000 { return Err("Linienabstand ist für diese Größe zu fein (zu viele Linien)".into()); }
    // the row k lies at y0 + (k + 0.5) * interval
    let mut rows: Vec<Vec<(f64, f64)>> = vec![vec![]; n];
    for shape in &rings {
        let mut xs: Vec<Vec<f64>> = vec![vec![]; n];
        for ring in shape {
            for i in 0..ring.len() {
                let (a, b) = (ring[i], ring[(i + 1) % ring.len()]);
                if a.1 == b.1 { continue; }
                let (lo, hi) = if a.1 < b.1 { (a, b) } else { (b, a) };
                // rows whose y lies in [lo.y, hi.y): half-open, so a corner shared by two edges counts once
                let k0 = (((lo.1 - y0) / interval) - 0.5).ceil().max(0.0) as usize;
                let mut k = k0;
                while k < n { let y = y0 + (k as f64 + 0.5) * interval; if y >= hi.1 { break; } if y >= lo.1 { xs[k].push(lo.0 + (y - lo.1) * (hi.0 - lo.0) / (hi.1 - lo.1)); } k += 1; }
            }
        }
        for (k, row) in xs.iter_mut().enumerate() {
            row.sort_by(|a, b| a.partial_cmp(b).unwrap());
            for pair in row.chunks_exact(2) { rows[k].push((pair[0], pair[1])); }
        }
    }
    let (sb, cb) = angle.to_radians().sin_cos();
    let mut out = vec![];
    for (k, row) in rows.iter_mut().enumerate() {
        row.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap());
        let mut merged: Vec<(f64, f64)> = vec![];
        for &(a, b) in row.iter() { match merged.last_mut() { Some(l) if a <= l.1 => l.1 = l.1.max(b), _ => merged.push((a, b)) } }
        let y = y0 + (k as f64 + 0.5) * interval;
        if k % 2 == 1 { merged.reverse(); }
        for (a, b) in merged {
            if (b - a).abs() < 0.01 { continue; }
            let (p, q) = if k % 2 == 1 { ((b, y), (a, y)) } else { ((a, y), (b, y)) };
            out.push((rot(p, sb, cb), rot(q, sb, cb)));
        }
    }
    if out.is_empty() { Err("Keine geschlossenen Formen zum Füllen".into()) } else { Ok(out) }
}

/// Fill mode: burn hatch lines inside the closed shapes.
pub fn plan_fill(shapes: &[Vec<Vec<Pt>>], size: Pt, p: &LParams) -> Result<LaserPlan, String> {
    let lines = hatch(shapes, p.interval, p.angle)?;
    // the engine takes an SVG: every hatch line is an open path in millimetres
    let mut d = String::new();
    for (a, b) in &lines { d += &format!("M{:.3} {:.3}L{:.3} {:.3}", a.0 + size.0 / 2.0, size.1 / 2.0 - a.1, b.0 + size.0 / 2.0, size.1 / 2.0 - b.1); }
    let svg = format!("<svg xmlns='http://www.w3.org/2000/svg' width='{}mm' height='{}mm' viewBox='0 0 {} {}'><path d='{d}' fill='none' stroke='black'/></svg>", size.0, size.1, size.0, size.1);
    plan_vector(&svg, size, p)
}

/// Image mode: engrave an image `p.width` mm wide, centred at (p.x, p.y).
pub fn plan_image(img: &image::DynamicImage, p: &LParams, img_mode: i32, invert: i32) -> Result<LaserPlan, String> {
    let (iw, ih) = (img.width() as f64, img.height() as f64);
    let height = p.width * ih / iw;
    if p.width / p.interval * (height / p.interval) > MAX_CELLS { return Err("Linienabstand ist für diese Größe zu fein (zu viele Punkte)".into()); }
    let s = RasterSettings { width_mm: p.width, height_mm: height, fill_interval: p.interval, mode: match img_mode { 1 => Mode::Greyscale, 2 => Mode::Halftone((p.cell / p.interval).round().max(2.0) as u32), _ => Mode::Bw },
        grey: GreyConv::Luma, invert: invert == 1, bw_threshold: p.threshold, work_speed: p.speed, jog_speed: 3000.0, power_percent: p.power, ..Default::default() };
    let mut tp = raster_toolpath(img, &s).map_err(|e| format!("{e:?}"))?;
    tp["positionX"] = json!(p.x); tp["positionY"] = json!(p.y); tp["rotationB"] = json!(0.0);
    let (burn, nx, ny) = burn_bitmap(img, &s).map_err(|e| format!("{e:?}"))?;
    if !burn.iter().any(|&b| b) { return Err("Das Bild brennt nichts (alles hell): Schwellwert oder „Invertiert“ ändern".into()); }
    let (w, h) = (nx as f64 * p.interval, ny as f64 * p.interval);
    let rows = tp["data"].as_array().map_or(0, |d| d.iter().filter(|c| c.get("G").and_then(|g| g.as_u64()) == Some(1) && c.get("Y").is_some()).count());
    let seconds = passes_time(&tp, p);
    Ok(LaserPlan { tp, cuts: vec![], rapids: vec![], bitmap: Some(Bitmap { burn, nx, ny, rect: (p.x - w / 2.0, p.y - h / 2.0, p.x + w / 2.0, p.y + h / 2.0) }), seconds, rows, parts: vec![] })
}

/// Width and height of what the laser covers, in mm.
pub fn extent(plan: &LaserPlan) -> Pt {
    if let Some(b) = &plan.bitmap { return (b.rect.2 - b.rect.0, b.rect.3 - b.rect.1); }
    let pts = plan.cuts.iter().flat_map(|(a, b)| [*a, *b]);
    let (x0, y0, x1, y1) = pts.fold((f64::MAX, f64::MAX, f64::MIN, f64::MIN), |m, p| (m.0.min(p.0), m.1.min(p.1), m.2.max(p.0), m.3.max(p.1)));
    if x1 < x0 { (0.0, 0.0) } else { (x1 - x0, y1 - y0) }
}

/// A job larger than the work area cannot run: the machine would drive into its end stops. Returns the reason if so.
pub fn too_big(plan: &LaserPlan) -> Option<String> {
    let (w, h) = extent(plan);
    if w > BED.0 + 1e-6 || h > BED.1 + 1e-6 {
        Some(format!("Der Auftrag ist {w:.0} × {h:.0} mm groß, die Arbeitsfläche {:.0} × {:.0} mm. Kleiner skalieren, dann G-Code speichern.", BED.0, BED.1))
    } else { None }
}

/// The G-code file for the Snapmaker 2.0 A350 with the 10 W laser (Marlin flavour). The work origin is the middle of
/// the document: put the laser there when you set the work origin on the machine.
pub fn gcode(plan: &LaserPlan, p: &LParams, note: &str) -> String {
    if !plan.parts.is_empty() { return gcode_layers(plan, p, note); }
    let cfg = json!({"jogSpeed": 3000, "workSpeed": p.speed, "plungeSpeed": 800, "dwellTime": 5, "fixedPowerEnabled": true, "fixedPower": p.power,
        "multiPassEnabled": true, "multiPasses": p.passes, "initialHeightOffset": 0, "multiPassDepth": p.pass_depth, "pathType": "path", "movementMode": "greyscale-line"});
    let job = Job { head_type: "laser".into(), tool_head: "LASER_10000mW".into(), series: "Snapmaker 2.0 A350".into(), grbl: false, work_size: BED,
        origin: "center".into(), thumbnail: None,
        trailer: vec![format!(";{note}"), ";NOT VERIFIED ON A MACHINE: first run on scrap, supervised, low power".into(), "".into()] };
    build_gcode(&plan.tp, cfg.as_object().unwrap(), &job)
}

/// Layers in one file: each layer's body (with its own speed, power and multi-pass) after one header.
fn gcode_layers(plan: &LaserPlan, p: &LParams, note: &str) -> String {
    use luban_toolpath_poc::gcode::{build_gcode_with_body, multi_pass, parse_lines};
    let mut body: Vec<String> = vec![];
    for part in &plan.parts {
        let cfg = json!({"jogSpeed": 3000, "workSpeed": part.speed, "plungeSpeed": 800, "dwellTime": 5, "fixedPowerEnabled": true, "fixedPower": part.power,
            "multiPassEnabled": true, "multiPasses": part.passes, "initialHeightOffset": 0, "multiPassDepth": p.pass_depth, "pathType": "path", "movementMode": "greyscale-line"});
        let cfg = cfg.as_object().unwrap();
        body.push(format!("; Layer {}: power {} %, speed {} mm/min, {} pass(es)", part.layer + 1, part.power, part.speed, part.passes));
        body.extend(multi_pass(parse_lines(&part.tp, cfg), cfg));
    }
    // the header shows the strongest power and the highest speed of all layers; the multi-pass count is already in the body
    let power = plan.parts.iter().map(|x| x.power).fold(0.0, f64::max);
    let speed = plan.parts.iter().map(|x| x.speed).fold(0.0, f64::max);
    let cfg = json!({"jogSpeed": 3000, "workSpeed": speed, "fixedPowerEnabled": true, "fixedPower": power, "multiPassEnabled": false, "movementMode": "greyscale-line"});
    let job = Job { head_type: "laser".into(), tool_head: "LASER_10000mW".into(), series: "Snapmaker 2.0 A350".into(), grbl: false, work_size: BED,
        origin: "center".into(), thumbnail: None,
        trailer: vec![format!(";{note}"), ";NOT VERIFIED ON A MACHINE: first run on scrap, supervised, low power".into(), format!(";{} layers, run in order", plan.parts.len()), "".into()] };
    build_gcode_with_body(&plan.tp, cfg.as_object().unwrap(), &job, body)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn form(mode: i32) -> LForm { LForm { mode, img_mode: 0, invert: 0, v: ["60", "800", "1", "0", "0.1", "128", "40", "0", "0", "0", "1", "40", "600", "1", "20", "400", "2"].map(String::from), layers_used: [true, false, false] } }
    fn dark_square() -> image::DynamicImage {
        let mut im = image::RgbImage::from_pixel(20, 10, image::Rgb([255, 255, 255]));
        for y in 2..8 { for x in 4..16 { im.put_pixel(x, y, image::Rgb([0, 0, 0])); } }
        image::DynamicImage::ImageRgb8(im)
    }
    const SVG: &str = "<svg xmlns='http://www.w3.org/2000/svg' width='100mm' height='60mm' viewBox='0 0 100 60'><rect x='20' y='10' width='60' height='40' fill='none' stroke='black'/></svg>";

    #[test]
    fn the_form_is_checked_field_by_field() {
        assert!(validate(&form(0)).is_ok());
        let mut f = form(0); f.v[0] = "0".into(); f.v[1] = "x".into(); f.v[2] = "2.5".into();
        let e = validate(&f).unwrap_err(); assert!(e[0].is_some() && e[1].is_some() && e[2].is_some() && e[4].is_none());
        // image-only fields are ignored in vector mode and checked in image mode
        let mut f = form(0); f.v[4] = "abc".into(); f.v[6] = "-5".into(); assert!(validate(&f).is_ok());
        f.mode = IMAGE; let e = validate(&f).unwrap_err(); assert!(e[4].is_some() && e[6].is_some());
        // the threshold only matters for black and white
        let mut f = form(IMAGE); f.v[5] = "999".into(); assert!(validate(&f).is_err()); f.img_mode = 1; assert!(validate(&f).is_ok());
        // the focus step only with several passes
        let mut f = form(0); f.v[3] = "abc".into(); assert!(validate(&f).is_ok()); f.v[2] = "3".into(); assert!(validate(&f).unwrap_err()[3].is_some());
        // decimal comma, limits
        let mut f = form(0); f.v[0] = "12,5".into(); assert_eq!(validate(&f).unwrap().power, 12.5);
        f.v[0] = "101".into(); assert!(validate(&f).is_err());
        let mut f = form(IMAGE); f.v[6] = "321".into(); assert!(validate(&f).is_err(), "wider than the bed");
        f.v[6] = "NaN".into(); assert!(validate(&f).is_err());
        assert_eq!(visible(LINE, 0, false, [true, false, false]), [true, true, true, false, false, false, false, false, false, false, false, false, false, false, false, false, false]);
        assert_eq!(visible(IMAGE, 1, true, [true, true, true]), [true, true, true, true, true, false, true, true, true, false, false, false, false, false, false, false, false]);
        assert_eq!(visible(FILL, 0, false, [true, true, false]), [true, true, true, false, true, false, false, false, false, true, false, false, false, false, false, false, false]);
    }
    #[test]
    fn a_vector_plan_burns_the_lines_and_the_power_reaches_the_file() {
        let p = validate(&form(0)).unwrap();
        let plan = plan_vector(SVG, (100.0, 60.0), &p).unwrap();
        let len: f64 = plan.cuts.iter().map(|(a, b)| (b.0 - a.0).hypot(b.1 - a.1)).sum();
        assert!((len - 200.0).abs() < 0.5, "rectangle outline 2 x (60 + 40) mm: {len}");
        assert!(!plan.rapids.is_empty() && plan.seconds > 0.0);
        let g = gcode(&plan, &p, "test");
        assert!(g.contains(";header_type: laser") && g.contains(";machine: Snapmaker 2.0 A350") && g.contains(";gcode_flavor: marlin"));
        assert!(g.contains("S153"), "60 % of 255 is 153"); assert!(g.contains("F800"));
        assert!(g.contains(";NOT VERIFIED ON A MACHINE") && g.contains(";power(%): 60"));
        assert!(g.contains(";max_x(mm): 30") && g.contains(";origin: center"), "{}", g.lines().take(30).collect::<Vec<_>>().join("\n"));
    }
    #[test]
    fn passes_repeat_the_job_and_multiply_the_time() {
        let mut f = form(0); let p1 = validate(&f).unwrap(); f.v[2] = "3".into(); f.v[3] = "0.5".into(); let p3 = validate(&f).unwrap();
        let a = plan_vector(SVG, (100.0, 60.0), &p1).unwrap(); let b = plan_vector(SVG, (100.0, 60.0), &p3).unwrap();
        assert!((b.seconds / a.seconds - 3.0).abs() < 1e-9);
        let g = gcode(&b, &p3, "t");
        assert_eq!(g.matches("; Laser multi-pass, pass").count(), 3);
        assert_eq!(g.matches("G0 Z-0.5 F150").count(), 2, "the focus drops between passes, not before the first");
    }
    #[test]
    fn an_image_plan_places_the_bitmap_and_burns_the_dark_part() {
        let mut f = form(IMAGE); f.v[6] = "20".into(); f.v[7] = "30".into(); f.v[8] = "-10".into();
        let p = validate(&f).unwrap();
        let plan = plan_image(&dark_square(), &p, 0, 0).unwrap();
        let b = plan.bitmap.as_ref().unwrap();
        assert_eq!((b.nx, b.ny), (200, 100));
        let burnt = b.burn.iter().filter(|&&x| x).count() as f64 / b.burn.len() as f64;
        assert!(burnt > 0.30 && burnt < 0.45, "about 12 x 6 of 20 x 10 pixels is dark (the resampling softens the edge): {burnt}");
        assert!((b.rect.0 - 20.0).abs() < 1e-9 && (b.rect.2 - 40.0).abs() < 1e-9 && (b.rect.1 - -15.0).abs() < 1e-9 && (b.rect.3 - -5.0).abs() < 1e-9, "{:?}", b.rect);
        assert!(plan.rows > 0 && plan.seconds > 0.0);
        let g = gcode(&plan, &p, "t");
        // the burned part (12 mm wide, 6 mm tall) sits around x = 30 and y = -10: the position is added in the file
        let get = |k: &str| g.lines().find_map(|l| l.strip_prefix(k)).and_then(|v| v.trim().parse::<f64>().ok()).unwrap();
        assert!((get(";min_x(mm):") - 23.7).abs() < 0.5 && (get(";max_x(mm):") - 36.3).abs() < 0.5, "{g}");
        assert!(get(";min_y(mm):") < -12.0 && get(";max_y(mm):") > -8.0 && get(";max_y(mm):") < -5.0);
        // inverted: the light part burns instead
        let inv = plan_image(&dark_square(), &p, 0, 1).unwrap().bitmap.unwrap();
        let total = inv.burn.iter().filter(|&&x| x).count() + b.burn.iter().filter(|&&x| x).count();
        assert!((total as f64 / b.burn.len() as f64 - 1.0).abs() < 0.01, "light and dark burns are complements: {total}");
    }
    #[test]
    fn layers_run_in_order_each_with_its_own_power_speed_and_passes() {
        use luban_toolpath_poc::design::{Design, Shape};
        let mut f = form(LINE); f.v[11] = "40".into(); f.v[12] = "600".into(); f.v[13] = "2".into(); f.layers_used = [true, true, false];
        let p = validate(&f).unwrap();
        let svg = |sh: Shape| Design { size: (100.0, 100.0), shapes: vec![sh] }.to_svg();
        let plan = plan_layers(&[(0, svg(Shape::rect(-20.0, 0.0, 10.0, 10.0))), (1, svg(Shape::rect(20.0, 0.0, 10.0, 10.0)))], (100.0, 100.0), &p).unwrap();
        assert_eq!(plan.parts.len(), 2);
        let g = gcode(&plan, &p, "t");
        let (a, b) = (g.find("; Layer 1: power 60 %, speed 800 mm/min, 1 pass").unwrap(), g.find("; Layer 2: power 40 %, speed 600 mm/min, 2 pass").unwrap());
        assert!(a < b, "layer 1 first");
        assert_eq!(g.matches("S153").count(), 1, "layer 1 burns at 60 % once");
        assert_eq!(g.matches("S102").count(), 2, "layer 2 burns at 40 % in two passes");
        assert!(g.contains("F800") && g.contains("F600"));
        assert!(g.contains("2 layers") && g.contains("NOT VERIFIED"));
        assert!(plan.seconds > 0.0 && !plan.cuts.is_empty());
        // an unused layer's bad field does not block the form
        let mut f2 = form(LINE); f2.v[11] = "999".into(); assert!(validate(&f2).is_ok());
        f2.layers_used = [true, true, false]; assert!(validate(&f2).is_err());
    }
    #[test]
    fn halftone_burns_dots_and_checks_the_cell_width() {
        let grey = image::DynamicImage::ImageRgb8(image::RgbImage::from_pixel(40, 40, image::Rgb([128, 128, 128])));
        let mut f = form(IMAGE); f.img_mode = 2; f.v[6] = "20".into(); f.v[10] = "1".into();
        let p = validate(&f).unwrap();
        let b = plan_image(&grey, &p, 2, 0).unwrap().bitmap.unwrap();
        let share = b.burn.iter().filter(|&&x| x).count() as f64 / b.burn.len() as f64;
        assert!((share - 0.5).abs() < 0.12, "mid grey: {share}");
        f.v[10] = "0.15".into(); assert!(validate(&f).is_err(), "cell below the allowed range");
        f.v[10] = "0.15".into(); f.v[4] = "0.1".into(); f.img_mode = 2; assert!(validate(&f).is_err());
        f.v[10] = "0.3".into(); f.v[4] = "0.2".into(); assert!(validate(&f).is_err(), "cell must be at least twice the interval");
    }
    #[test]
    fn nothing_to_burn_and_too_fine_a_grid_are_reported() {
        let white = image::DynamicImage::ImageRgb8(image::RgbImage::from_pixel(8, 8, image::Rgb([255, 255, 255])));
        let p = validate(&form(IMAGE)).unwrap();
        assert!(plan_image(&white, &p, 0, 0).unwrap_err().contains("brennt nichts"));
        let mut f = form(IMAGE); f.v[4] = "0.05".into(); f.v[6] = "320".into(); let fine = validate(&f).unwrap();
        let tall = image::DynamicImage::ImageRgb8(image::RgbImage::from_pixel(8, 100, image::Rgb([0, 0, 0])));
        assert!(plan_image(&tall, &fine, 0, 0).unwrap_err().contains("zu fein"));
        assert!(plan_vector("<svg xmlns='http://www.w3.org/2000/svg' width='10mm' height='10mm'/>", (10.0, 10.0), &validate(&form(0)).unwrap()).is_err());
    }
    #[test]
    fn a_job_larger_than_the_bed_is_flagged() {
        let p = validate(&form(0)).unwrap();
        let small = plan_vector(SVG, (100.0, 60.0), &p).unwrap();
        assert!(too_big(&small).is_none());
        let (w, h) = extent(&small); assert!((w - 60.0).abs() < 0.1 && (h - 40.0).abs() < 0.1);
        let big_svg = "<svg xmlns='http://www.w3.org/2000/svg' width='400mm' height='100mm' viewBox='0 0 400 100'><rect x='10' y='10' width='380' height='80' fill='none' stroke='black'/></svg>";
        let big = plan_vector(big_svg, (400.0, 100.0), &p).unwrap();
        assert!(too_big(&big).unwrap().contains("380 × 80"));
        let mut f = form(IMAGE); f.v[6] = "320".into(); assert!(too_big(&plan_image(&dark_square(), &validate(&f).unwrap(), 0, 0).unwrap()).is_none(), "exactly the bed width is fine");
        let mut f = form(IMAGE); f.v[6] = "100".into(); f.v[8] = "190".into(); let moved = plan_image(&dark_square(), &validate(&f).unwrap(), 0, 0).unwrap();
        assert!(too_big(&moved).is_none(), "a job is judged by its size: the work origin is set on the machine");
    }
    fn sq(x: f64, y: f64, w: f64, h: f64) -> Vec<Vec<Pt>> { vec![vec![(x, y), (x + w, y), (x + w, y + h), (x, y + h)]] }
    fn total(l: &[Seg]) -> f64 { l.iter().map(|(a, b)| (b.0 - a.0).hypot(b.1 - a.1)).sum() }
    #[test]
    fn hatch_covers_the_area_in_rows_that_alternate_direction() {
        let h = hatch(&[sq(0.0, 0.0, 20.0, 10.0)], 1.0, 0.0).unwrap();
        assert_eq!(h.len(), 10, "ten rows"); assert!((total(&h) - 200.0).abs() < 1e-9, "area / interval");
        assert!(h[0].0 .0 < h[0].1 .0 && h[1].0 .0 > h[1].1 .0 && h[2].0 .0 < h[2].1 .0, "boustrophedon");
        assert!((h[0].0 .1 - 0.5).abs() < 1e-9, "rows sit in the middle of their strip");
        // four times as many lines at a quarter of the spacing
        assert!((total(&hatch(&[sq(0.0, 0.0, 20.0, 10.0)], 0.25, 0.0).unwrap()) - 200.0 / 0.25).abs() < 1e-6);
    }
    #[test]
    fn holes_stay_empty_and_overlaps_are_burnt_once() {
        let mut plate = sq(0.0, 0.0, 20.0, 20.0); plate.extend(sq(5.0, 5.0, 10.0, 10.0)); // even-odd: a 10 x 10 hole
        assert!((total(&hatch(&[plate], 1.0, 0.0).unwrap()) - 300.0).abs() < 1e-6);
        let two = [sq(0.0, 0.0, 10.0, 10.0), sq(5.0, 0.0, 10.0, 10.0)]; // overlap of 5 x 10
        assert!((total(&hatch(&two, 1.0, 0.0).unwrap()) - 150.0).abs() < 1e-6, "union area 150, not 200");
        // a gap between two shapes in the same row gives two separate lines
        let apart = [sq(0.0, 0.0, 4.0, 4.0), sq(10.0, 0.0, 4.0, 4.0)];
        assert_eq!(hatch(&apart, 1.0, 0.0).unwrap().len(), 8);
    }
    #[test]
    fn the_angle_turns_the_lines_not_the_covered_area() {
        let s = [sq(-10.0, -10.0, 20.0, 20.0)];
        for angle in [0.0, 45.0, 90.0, 135.0] {
            let h = hatch(&s, 0.5, angle).unwrap();
            let t = total(&h);
            assert!((t - 800.0).abs() < 8.0, "angle {angle}: {t}");
            let (a, b) = h[h.len() / 2]; let dir = (b.1 - a.1).atan2(b.0 - a.0).to_degrees().rem_euclid(180.0);
            assert!((dir - angle).abs() < 1e-6 || (dir - angle).abs() > 179.999, "angle {angle}: lines run at {dir}");
        }
        // every line end lies inside the shape (or on its edge)
        for (a, b) in hatch(&s, 0.5, 45.0).unwrap() { for p in [a, b] { assert!(p.0.abs() <= 10.0 + 1e-6 && p.1.abs() <= 10.0 + 1e-6); } }
    }
    #[test]
    fn nothing_to_fill_and_too_fine_a_grid_are_reported() {
        assert!(hatch(&[], 1.0, 0.0).is_err());
        assert!(hatch(&[sq(0.0, 0.0, 10.0, 400.0)], 0.005, 0.0).unwrap_err().contains("zu fein"));
    }
    #[test]
    fn a_fill_plan_goes_through_the_engine_and_into_the_file() {
        let mut f = form(FILL); f.v[4] = "0.5".into(); f.v[9] = "30".into();
        let p = validate(&f).unwrap(); assert_eq!(p.angle, 30.0);
        let plan = plan_fill(&[sq(-20.0, -10.0, 40.0, 20.0)], (100.0, 60.0), &p).unwrap();
        let len: f64 = plan.cuts.iter().map(|(a, b)| (b.0 - a.0).hypot(b.1 - a.1)).sum();
        assert!((len - 800.0 / 0.5).abs() < 25.0, "area 800 / interval 0.5 = 1600 mm of lines: {len}");
        assert!(too_big(&plan).is_none() && plan.seconds > 0.0);
        let g = gcode(&plan, &p, "t");
        assert!(g.contains("S153") && g.contains(";power(%): 60"));
        // a bad angle is an error only in fill mode
        let mut f = form(LINE); f.v[9] = "200".into(); assert!(validate(&f).is_ok()); f.mode = FILL; assert!(validate(&f).unwrap_err()[9].is_some());
    }
    #[test]
    fn segments_separate_burning_from_travel() {
        let tp = json!({"data": [{"G": 0, "X": 0.0, "Y": 0.0}, {"G": 0, "X": 5.0, "Y": 0.0}, {"G": 1, "X": 10.0, "S": 255.0}, {"G": 1, "Y": 5.0},
            {"G": 1, "X": 20.0, "S": 0.0}, {"G": 1, "X": 25.0, "S": 255.0}, {"M": 5, "S": 0.0}]});
        let (c, r) = segments(&tp);
        assert_eq!(c.len(), 3); assert_eq!(r.len(), 2);
        assert_eq!(r[1], ((10.0, 5.0), (20.0, 5.0)), "a move with the laser off is travel");
    }
}
