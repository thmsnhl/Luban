//! Laser mode: the form, the plan (what the laser does) for a vector drawing or an image, and the G-code file.
//! No UI in here, so it can be tested on its own.
use luban_toolpath_poc::gcode::{build_gcode, Job};
use luban_toolpath_poc::raster::{raster_toolpath, burn_bitmap, GreyConv, Mode, RasterSettings};
use luban_toolpath_poc::{laser_vector_toolpath, LaserVectorSettings};
use serde_json::{json, Value};

pub type Pt = (f64, f64);
pub type Seg = (Pt, Pt);

/// Field order: power, speed, passes, focus step per pass, line interval, threshold, image width, centre X, centre Y.
pub const NAMES: [&str; 9] = ["Leistung", "Geschwindigkeit", "Durchgänge", "Fokus je Durchgang", "Linienabstand", "Schwellwert", "Bildbreite", "Mitte X", "Mitte Y"];
pub type Errs = [Option<String>; 9];

/// Beds and limits of the Snapmaker 2.0 A350 with the 10 W laser.
pub const BED: (f64, f64) = (320.0, 350.0);
pub const MAX_CELLS: f64 = 25_000_000.0;

#[derive(Clone, Debug)]
pub struct LForm {
    /// 0 = Linie (vector), 1 = Bild (raster)
    pub mode: i32,
    /// 0 = black and white, 1 = greyscale (dithered)
    pub img_mode: i32,
    /// 0 = dark burns, 1 = light burns
    pub invert: i32,
    pub v: [String; 9],
}

#[derive(Clone, Debug, PartialEq)]
pub struct LParams {
    pub power: f64, pub speed: f64, pub passes: usize, pub pass_depth: f64,
    pub interval: f64, pub threshold: f64, pub width: f64, pub x: f64, pub y: f64,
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

/// Which fields apply: the line interval, width and position only for an image, the threshold only for black and
/// white, the focus step only with more than one pass.
pub fn visible(mode: i32, img_mode: i32, many_passes: bool) -> [bool; 9] {
    [true, true, true, many_passes, mode == 1, mode == 1 && img_mode == 0, mode == 1, mode == 1, mode == 1]
}

pub fn validate(f: &LForm) -> Result<LParams, Errs> {
    let vis = visible(f.mode, f.img_mode, whole(&f.v[2], 1, 20).map_or(false, |n| n > 1));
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
    if e.iter().any(|x| x.is_some()) { return Err(e); }
    Ok(LParams { power, speed, passes, pass_depth, interval, threshold, width, x, y })
}

/// A bitmap of what an image burns, placed on the canvas. Row 0 is the top of the image.
#[derive(Clone, Debug)]
pub struct Bitmap { pub burn: Vec<bool>, pub nx: usize, pub ny: usize, pub rect: (f64, f64, f64, f64) }

#[derive(Clone, Debug)]
pub struct LaserPlan { pub tp: Value, pub cuts: Vec<Seg>, pub rapids: Vec<Seg>, pub bitmap: Option<Bitmap>, pub seconds: f64, pub rows: usize }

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
    Ok(LaserPlan { tp, cuts, rapids, bitmap: None, seconds, rows: 0 })
}

/// Image mode: engrave an image `p.width` mm wide, centred at (p.x, p.y).
pub fn plan_image(img: &image::DynamicImage, p: &LParams, img_mode: i32, invert: i32) -> Result<LaserPlan, String> {
    let (iw, ih) = (img.width() as f64, img.height() as f64);
    let height = p.width * ih / iw;
    if p.width / p.interval * (height / p.interval) > MAX_CELLS { return Err("Linienabstand ist für diese Größe zu fein (zu viele Punkte)".into()); }
    let s = RasterSettings { width_mm: p.width, height_mm: height, fill_interval: p.interval, mode: if img_mode == 1 { Mode::Greyscale } else { Mode::Bw },
        grey: GreyConv::Luma, invert: invert == 1, bw_threshold: p.threshold, work_speed: p.speed, jog_speed: 3000.0, power_percent: p.power, ..Default::default() };
    let mut tp = raster_toolpath(img, &s).map_err(|e| format!("{e:?}"))?;
    tp["positionX"] = json!(p.x); tp["positionY"] = json!(p.y); tp["rotationB"] = json!(0.0);
    let (burn, nx, ny) = burn_bitmap(img, &s).map_err(|e| format!("{e:?}"))?;
    if !burn.iter().any(|&b| b) { return Err("Das Bild brennt nichts (alles hell): Schwellwert oder „Invertiert“ ändern".into()); }
    let (w, h) = (nx as f64 * p.interval, ny as f64 * p.interval);
    let rows = tp["data"].as_array().map_or(0, |d| d.iter().filter(|c| c.get("G").and_then(|g| g.as_u64()) == Some(1) && c.get("Y").is_some()).count());
    let seconds = passes_time(&tp, p);
    Ok(LaserPlan { tp, cuts: vec![], rapids: vec![], bitmap: Some(Bitmap { burn, nx, ny, rect: (p.x - w / 2.0, p.y - h / 2.0, p.x + w / 2.0, p.y + h / 2.0) }), seconds, rows })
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
    let cfg = json!({"jogSpeed": 3000, "workSpeed": p.speed, "plungeSpeed": 800, "dwellTime": 5, "fixedPowerEnabled": true, "fixedPower": p.power,
        "multiPassEnabled": true, "multiPasses": p.passes, "initialHeightOffset": 0, "multiPassDepth": p.pass_depth, "pathType": "path", "movementMode": "greyscale-line"});
    let job = Job { head_type: "laser".into(), tool_head: "LASER_10000mW".into(), series: "Snapmaker 2.0 A350".into(), grbl: false, work_size: BED,
        origin: "center".into(), thumbnail: None,
        trailer: vec![format!(";{note}"), ";NOT VERIFIED ON A MACHINE: first run on scrap, supervised, low power".into(), "".into()] };
    build_gcode(&plan.tp, cfg.as_object().unwrap(), &job)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn form(mode: i32) -> LForm { LForm { mode, img_mode: 0, invert: 0, v: ["60", "800", "1", "0", "0.1", "128", "40", "0", "0"].map(String::from) } }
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
        f.mode = 1; let e = validate(&f).unwrap_err(); assert!(e[4].is_some() && e[6].is_some());
        // the threshold only matters for black and white
        let mut f = form(1); f.v[5] = "999".into(); assert!(validate(&f).is_err()); f.img_mode = 1; assert!(validate(&f).is_ok());
        // the focus step only with several passes
        let mut f = form(0); f.v[3] = "abc".into(); assert!(validate(&f).is_ok()); f.v[2] = "3".into(); assert!(validate(&f).unwrap_err()[3].is_some());
        // decimal comma, limits
        let mut f = form(0); f.v[0] = "12,5".into(); assert_eq!(validate(&f).unwrap().power, 12.5);
        f.v[0] = "101".into(); assert!(validate(&f).is_err());
        let mut f = form(1); f.v[6] = "321".into(); assert!(validate(&f).is_err(), "wider than the bed");
        f.v[6] = "NaN".into(); assert!(validate(&f).is_err());
        assert_eq!(visible(0, 0, false), [true, true, true, false, false, false, false, false, false]);
        assert_eq!(visible(1, 1, true), [true, true, true, true, true, false, true, true, true]);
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
        let mut f = form(1); f.v[6] = "20".into(); f.v[7] = "30".into(); f.v[8] = "-10".into();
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
    fn nothing_to_burn_and_too_fine_a_grid_are_reported() {
        let white = image::DynamicImage::ImageRgb8(image::RgbImage::from_pixel(8, 8, image::Rgb([255, 255, 255])));
        let p = validate(&form(1)).unwrap();
        assert!(plan_image(&white, &p, 0, 0).unwrap_err().contains("brennt nichts"));
        let mut f = form(1); f.v[4] = "0.05".into(); f.v[6] = "320".into(); let fine = validate(&f).unwrap();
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
        let mut f = form(1); f.v[6] = "320".into(); assert!(too_big(&plan_image(&dark_square(), &validate(&f).unwrap(), 0, 0).unwrap()).is_none(), "exactly the bed width is fine");
        let mut f = form(1); f.v[6] = "100".into(); f.v[8] = "190".into(); let moved = plan_image(&dark_square(), &validate(&f).unwrap(), 0, 0).unwrap();
        assert!(too_big(&moved).is_none(), "a job is judged by its size: the work origin is set on the machine");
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
