//! UI toolkit spike: the Signal design in Slint, rendering headless with the software renderer.
//! The canvas is drawn by our own code (tiny-skia) and handed to Slint as an image: Slint has no immediate-mode canvas.
use luban_toolpath_poc::cnc::*;
use serde_json::Value;
use slint::platform::software_renderer::{MinimalSoftwareWindow, RepaintBufferType, Rgb565Pixel};
use slint::{ComponentHandle, PhysicalSize, Rgba8Pixel, SharedPixelBuffer};
use std::rc::Rc;
use std::time::Instant;

slint::include_modules!();

struct Headless { window: Rc<MinimalSoftwareWindow> }
impl slint::platform::Platform for Headless {
    fn create_window_adapter(&self) -> Result<Rc<dyn slint::platform::WindowAdapter>, slint::PlatformError> { Ok(self.window.clone()) }
}

/// The tool footprint (a wide stroke) is only drawn up to this many segments: about 10 ms per 1000 segments (200 ms at 20k, seconds at 200k). Past 20k the centre line drops to a 1 px hairline, which tiny-skia draws on a fast path.
const SWATH_MAX: usize = 3_000;
type Seg = ((f64, f64), (f64, f64));

/// Everything the canvas shows: the design, the tool path and the tool footprint width.
#[derive(Debug)]
struct Scene { design: Vec<(Vec<(f64, f64)>, bool)>, segs: Vec<Seg>, tool_d: f64 }

/// The design outline in output coordinates (mm, centred, Y up), as the toolpath code sees it.
fn design_of(svg: &str) -> Vec<(Vec<(f64, f64)>, bool)> {
    luban_toolpath_poc::raw_subpaths(svg, &luban_toolpath_poc::LaserVectorSettings { width_mm: 120.0, height_mm: 80.0, ..Default::default() }).unwrap_or_default()
}

fn star_svg() -> String {
    let star: Vec<String> = (0..10).map(|k| { let r = if k % 2 == 0 { 38.0 } else { 17.0 }; let a = std::f64::consts::PI * k as f64 / 5.0;
        format!("{}{:.2} {:.2}", if k == 0 { "M" } else { "L" }, 60.0 + r * a.cos(), 40.0 + r * a.sin()) }).collect();
    format!("<svg xmlns='http://www.w3.org/2000/svg' width='120' height='80' viewBox='0 0 120 80'><path d='{} Z' fill='none' stroke='black'/></svg>", star.join(" "))
}

/// Parse a form field ("3.175" or "3,175") into a number within [min, max].
fn field(s: &str, min: f64, max: f64) -> Result<f64, String> {
    let v: f64 = s.trim().replace(',', ".").parse().map_err(|_| "keine Zahl".to_string())?;
    if !v.is_finite() { return Err("keine Zahl".into()); }
    if v < min || v > max { return Err(format!("zwischen {min} und {max} mm")); }
    Ok(v)
}

/// Per-field problems; `None` means the field is fine.
#[derive(Default, Debug)]
struct FieldErrs { tool: Option<String>, stepover: Option<String>, depth: Option<String> }
impl FieldErrs {
    fn first(&self) -> Option<String> {
        [("Werkzeugdurchmesser", &self.tool), ("Zustellung seitlich", &self.stepover), ("Frästiefe", &self.depth)]
            .into_iter().find_map(|(n, e)| e.as_ref().map(|e| format!("{n}: {e}")))
    }
}

/// Validate the form. mode: 0 = Linie, 1 = Außen, 2 = Innen, 3 = Tasche. The step-over only matters for a pocket,
/// where it may not exceed the tool diameter (that would leave uncut strips between the rows).
fn validate(mode: i32, tool: &str, stepover: &str, depth: &str) -> Result<(f64, f64, f64), FieldErrs> {
    let mut e = FieldErrs::default();
    // Linie follows the line itself, so the tool diameter only matters for Außen, Innen and Tasche.
    let t = if mode >= 1 { field(tool, 0.1, 25.0).map_err(|m| e.tool = Some(m)).ok() } else { Some(field(tool, 0.1, 25.0).unwrap_or(3.175)) };
    let d = field(depth, 0.05, 50.0).map_err(|m| e.depth = Some(m)).ok();
    let so = if mode == 3 {
        match field(stepover, 0.05, 25.0) {
            Ok(v) if t.map_or(false, |t| v > t) => { e.stepover = Some("größer als der Werkzeugdurchmesser".into()); None }
            Ok(v) => Some(v),
            Err(m) => { e.stepover = Some(m); None }
        }
    } else { Some(1.0) };
    match (t, so, d) { (Some(t), Some(so), Some(d)) if e.first().is_none() => Ok((t, so, d)), _ => Err(e) }
}

/// Run our CNC toolpath for the form values. Returns the scene and the time estimate in s.
fn compute(svg: &str, mode: i32, tool: &str, stepover: &str, depth: &str) -> Result<(Scene, f64), String> {
    let (tool, stepover, depth) = validate(mode, tool, stepover, depth).map_err(|e| e.first().unwrap_or_default())?;
    let path_type = match mode { 0 => PathType::Path, 1 => PathType::Outline, 2 => PathType::Inside, _ => PathType::Pocket };
    let s = CncPathSettings { width_mm: 120.0, height_mm: 80.0, target_depth: depth, step_down: 1.0, step_over: stepover, tool_diameter: tool, path_type, ..Default::default() };
    let tp = cnc_path_toolpath(svg, &s).map_err(|e| format!("{e:?}"))?;
    let segs = cut_segments(&tp);
    if segs.is_empty() {
        return Err(match mode { 2 => "Werkzeug ist größer als die Form: innen nicht fräsbar".into(), 3 => "Werkzeug ist größer als die Form: keine Tasche".into(), _ => "Kein Werkzeugweg erzeugt".into() });
    }
    Ok((Scene { design: design_of(svg), segs, tool_d: tool }, tp["estimatedTime"].as_f64().unwrap_or(0.0)))
}

type Last = std::cell::RefCell<[String; 3]>; // last valid tool, step-over, depth

/// Value to put back into the step-over field: the last valid one, but never above the current tool diameter.
fn restore_stepover(last: &str, tool: &str) -> String {
    match (field(last, 0.05, 25.0), field(tool, 0.1, 25.0)) {
        (Ok(l), Ok(t)) if l > t => tool.trim().replace(',', "."),
        _ => last.to_string(),
    }
}

/// Mark invalid fields, show the first problem, enable or disable the button and remember each field's last valid value.
fn refresh(app: &App, last: &Last) {
    let (mode, tool, stepover, depth) = (app.get_mode(), app.get_tool().to_string(), app.get_stepover().to_string(), app.get_depth().to_string());
    let e = match validate(mode, &tool, &stepover, &depth) { Ok(_) => FieldErrs::default(), Err(e) => e };
    {
        let mut l = last.borrow_mut();
        if mode >= 1 && e.tool.is_none() { l[0] = tool.clone(); }
        if mode == 3 && e.stepover.is_none() && e.tool.is_none() { l[1] = stepover.clone(); }
        if e.depth.is_none() { l[2] = depth.clone(); }
    }
    app.set_tool_bad(e.tool.is_some()); app.set_stepover_bad(e.stepover.is_some()); app.set_depth_bad(e.depth.is_some());
    app.set_error(e.first().unwrap_or_default().into());
    app.set_valid(e.first().is_none());
}

/// XY polylines of every cutting move (G1 that changes X or Y).
fn cut_segments(tp: &Value) -> Vec<Seg> {
    let (mut x, mut y) = (0.0, 0.0);
    let mut out = vec![];
    // every depth pass repeats the same XY moves; the preview shows each one once
    let mut seen = std::collections::HashSet::new();
    let key = |a: (f64, f64), b: (f64, f64)| ((a.0 * 1e4).round() as i64, (a.1 * 1e4).round() as i64, (b.0 * 1e4).round() as i64, (b.1 * 1e4).round() as i64);
    for c in tp["data"].as_array().unwrap() {
        if c.get("G").is_none() { continue; }
        let nx = c.get("X").and_then(|v| v.as_f64()).unwrap_or(x);
        let ny = c.get("Y").and_then(|v| v.as_f64()).unwrap_or(y);
        if c["G"] == 1 && c.get("Z").is_none() && (nx != x || ny != y) && seen.insert(key((x, y), (nx, ny))) { out.push(((x, y), (nx, ny))); }
        x = nx; y = ny;
    }
    out
}

fn draw(scene: &Scene, w: u32, h: u32, zoom: f64, pan: (f64, f64)) -> tiny_skia::Pixmap {
    use tiny_skia::*;
    let mut pm = Pixmap::new(w, h).unwrap();
    pm.fill(Color::from_rgba8(0xfa, 0xfa, 0xfa, 255));
    let base = (w as f64 / 130.0).min(h as f64 / 90.0) * zoom; // pixels per mm
    let to = |p: (f64, f64)| ((w as f64 / 2.0 + pan.0 + p.0 * base) as f32, (h as f64 / 2.0 + pan.1 - p.1 * base) as f32);
    // grid every 10 mm
    let mut grid = PathBuilder::new();
    for i in -7..=7 { let a = to((i as f64 * 10.0, -50.0)); let b = to((i as f64 * 10.0, 50.0)); grid.move_to(a.0, a.1); grid.line_to(b.0, b.1); }
    for j in -5..=5 { let a = to((-70.0, j as f64 * 10.0)); let b = to((70.0, j as f64 * 10.0)); grid.move_to(a.0, a.1); grid.line_to(b.0, b.1); }
    let mut gp = Paint::default(); gp.set_color_rgba8(0xeb, 0xeb, 0xeb, 255); gp.anti_alias = false;
    pm.stroke_path(&grid.finish().unwrap(), &gp, &Stroke { width: 1.0, ..Default::default() }, Transform::identity(), None);
    // the design: closed shapes filled light grey, every outline in a darker grey
    let mut fill = PathBuilder::new(); let mut line = PathBuilder::new();
    for (pts, closed) in &scene.design {
        if pts.len() < 2 { continue; }
        let b = if *closed && pts.len() >= 3 { &mut fill } else { &mut line };
        let p0 = to(pts[0]); b.move_to(p0.0, p0.1);
        for q in &pts[1..] { let q = to(*q); b.line_to(q.0, q.1); }
        if *closed { b.close(); }
    }
    let mut dp = Paint::default(); dp.set_color_rgba8(0xec, 0xec, 0xec, 255); dp.anti_alias = true;
    let mut op = Paint::default(); op.set_color_rgba8(0x8a, 0x8a, 0x8a, 255); op.anti_alias = true;
    for (path, filled) in [(fill.finish(), true), (line.finish(), false)] {
        if let Some(path) = path {
            if filled { pm.fill_path(&path, &dp, FillRule::EvenOdd, Transform::identity(), None); }
            pm.stroke_path(&path, &op, &Stroke { width: 1.5, ..Default::default() }, Transform::identity(), None);
        }
    }
    // the tool path: first the footprint of the tool (one translucent band as wide as the tool), then the centre line
    let mut pb = PathBuilder::new();
    for (a, b) in &scene.segs { let (p, q) = (to(*a), to(*b)); pb.move_to(p.0, p.1); pb.line_to(q.0, q.1); }
    if let Some(path) = pb.finish() {
        if scene.segs.len() <= SWATH_MAX {
            let mut swath = Paint::default(); swath.set_color_rgba8(0x1f, 0x62, 0xe0, 46); swath.anti_alias = true;
            pm.stroke_path(&path, &swath, &Stroke { width: (scene.tool_d * base) as f32, line_cap: LineCap::Round, line_join: LineJoin::Round, ..Default::default() }, Transform::identity(), None);
        }
        let mut p = Paint::default(); p.set_color_rgba8(0x1f, 0x62, 0xe0, 255); p.anti_alias = true;
        pm.stroke_path(&path, &p, &Stroke { width: if scene.segs.len() > 20_000 { 1.0 } else { 1.5 }, ..Default::default() }, Transform::identity(), None);
    }
    pm
}

fn main() {
    let arg = std::env::args().nth(1);
    let headless = arg.as_deref() == Some("--screenshot") || arg.as_deref().map_or(false, |a| a.ends_with(".png"));
    let out = std::env::args().nth(2).or(arg.clone().filter(|a| a.ends_with(".png"))).unwrap_or_else(|| "spike.png".into());
    let window = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
    if headless {
        slint::platform::set_platform(Box::new(Headless { window: window.clone() })).unwrap();
        window.set_size(PhysicalSize::new(1280, 800));
    }
    let app = App::new().unwrap();

    // toolpath from our crate: a concave star, with the tool, step-over and depth taken from the form fields
    let svg = star_svg();
    if let Some(m) = std::env::args().find_map(|a| a.strip_prefix("--mode=").and_then(|v| v.parse::<i32>().ok())) { app.set_mode(m); } // headless screenshots of every mode
    let t = Instant::now();
    let (scene, est) = compute(&svg, app.get_mode(), &app.get_tool(), &app.get_stepover(), &app.get_depth()).unwrap();
    let toolpath_ms = t.elapsed().as_secs_f64() * 1000.0;
    app.set_estimate(format!("{:.0} s", est).into());
    app.set_segments(format!("{}", scene.segs.len()).into());

    let (cw, ch) = (888u32, 696u32);
    let t = Instant::now();
    let pm = draw(&scene, cw, ch, 1.0, (0.0, 0.0));
    let draw_ms = t.elapsed().as_secs_f64() * 1000.0;
    let mut buf = SharedPixelBuffer::<Rgba8Pixel>::new(cw, ch);
    buf.make_mut_bytes().copy_from_slice(pm.data());
    app.set_preview(slint::Image::from_rgba8_premultiplied(buf));

    if !headless { return interactive(app, scene, svg); }
    if std::env::args().any(|a| a == "--bad") { app.set_tool("abc".into()); }
    refresh(&app, &Last::new([String::new(), String::new(), String::new()]));
    // render the whole window
    let mut frame = vec![Rgb565Pixel::default(); 0]; let _ = &mut frame;
    let t = Instant::now();
    let mut px = vec![slint::platform::software_renderer::PremultipliedRgbaColor::default(); 1280 * 800];
    window.draw_if_needed(|r| { r.render(&mut px, 1280); });
    let ui_ms = t.elapsed().as_secs_f64() * 1000.0;
    let mut img = image::RgbaImage::new(1280, 800);
    for (i, p) in px.iter().enumerate() { img.put_pixel((i % 1280) as u32, (i / 1280) as u32, image::Rgba([p.red, p.green, p.blue, p.alpha])); }
    img.save(&out).unwrap();

    // stress: canvas with many segments (pan/zoom re-draw cost)
    let big: Vec<_> = (0..200_000).map(|i| { let a = i as f64 * 0.001; ((a.cos() * 50.0, a.sin() * 30.0), ((a + 0.001).cos() * 50.0 + (i % 7) as f64 * 0.1, (a + 0.001).sin() * 30.0)) }).collect();
    let mid: Vec<_> = big.iter().take(3_000).cloned().collect();
    let mid = Scene { design: vec![], segs: mid, tool_d: 3.175 }; let t = Instant::now(); let _ = draw(&mid, cw, ch, 1.0, (0.0, 0.0)); let mid_ms = t.elapsed().as_secs_f64() * 1000.0;
    let t = Instant::now(); let big = Scene { design: vec![], segs: big, tool_d: 3.175 }; let _ = draw(&big, cw, ch, 1.0, (0.0, 0.0)); let big_ms = t.elapsed().as_secs_f64() * 1000.0;
    println!("toolpath {toolpath_ms:.1} ms, {} segments; draw {draw_ms:.1} ms; ui render {ui_ms:.1} ms; 3k segments with tool footprint {mid_ms:.1} ms; 200k segments {big_ms:.1} ms", scene.segs.len());
}

/// Windowed mode (macOS/Windows/Linux desktop): scroll to zoom around the pointer, drag to pan, menu bar, focus ring on the button.
fn interactive(app: App, scene: Scene, svg: String) {
    use std::cell::RefCell;
    struct View { zoom: f64, pan: (f64, f64), size: (u32, u32), scale: f64 }
    let view = Rc::new(RefCell::new(View { zoom: 1.0, pan: (0.0, 0.0), size: (888, 696), scale: app.window().scale_factor() as f64 }));
    let scene = Rc::new(RefCell::new(scene));
    let weak = app.as_weak();
    let redraw = {
        let (view, scene, weak) = (view.clone(), scene.clone(), weak.clone());
        Rc::new(move || {
            let v = view.borrow(); let t = Instant::now();
            let pm = draw(&scene.borrow(), v.size.0.max(1), v.size.1.max(1), v.zoom, v.pan);
            let mut buf = SharedPixelBuffer::<Rgba8Pixel>::new(pm.width(), pm.height());
            buf.make_mut_bytes().copy_from_slice(pm.data());
            if let Some(app) = weak.upgrade() { app.set_preview(slint::Image::from_rgba8_premultiplied(buf)); app.set_draw_time(format!("{:.1} ms", t.elapsed().as_secs_f64() * 1000.0).into()); }
        })
    };
    { let (view, redraw) = (view.clone(), redraw.clone());
      app.on_canvas_size(move |w, h| { { let mut v = view.borrow_mut(); let sc = v.scale; v.size = ((w as f64 * sc).round() as u32, (h as f64 * sc).round() as u32); } redraw(); }); }
    { let (view, redraw) = (view.clone(), redraw.clone());
      app.on_canvas_drag(move |dx, dy| { { let mut v = view.borrow_mut(); let sc = v.scale; v.pan.0 += dx as f64 * sc; v.pan.1 += dy as f64 * sc; } redraw(); }); }
    { let (view, redraw) = (view.clone(), redraw.clone());
      app.on_canvas_scroll(move |dy, x, y| { {
          let mut v = view.borrow_mut();
          if dy == 0.0 && x == 0.0 && y == 0.0 { v.zoom = 1.0; v.pan = (0.0, 0.0); } else {
              let f = (1.0f64 + 0.0015).powf(dy as f64); let nz = (v.zoom * f).clamp(0.2, 60.0); let k = nz / v.zoom;
              let (cx, cy) = (v.size.0 as f64 / 2.0, v.size.1 as f64 / 2.0); let (x, y) = (x as f64 * v.scale, y as f64 * v.scale);
              v.pan.0 = (x - cx) - ((x - cx) - v.pan.0) * k; v.pan.1 = (y - cy) - ((y - cy) - v.pan.1) * k; v.zoom = nz; } } redraw(); }); }
    { let w = weak.clone(); app.on_menu_quit(move || { if let Some(a) = w.upgrade() { let _ = a.hide(); } }); }
    app.on_menu_open(|| println!("menu: Öffnen"));
    let last: Rc<Last> = Rc::new(RefCell::new([app.get_tool().to_string(), app.get_stepover().to_string(), app.get_depth().to_string()]));
    { let (w, last) = (weak.clone(), last.clone()); app.on_fields_changed(move || { if let Some(a) = w.upgrade() { refresh(&a, &last); } }); }
    { let (w, last) = (weak.clone(), last.clone()); app.on_reset_tool(move || { if let Some(a) = w.upgrade() { a.set_tool(last.borrow()[0].clone().into()); } }); }
    { let (w, last) = (weak.clone(), last.clone()); app.on_reset_stepover(move || { if let Some(a) = w.upgrade() { let v = restore_stepover(&last.borrow()[1], &a.get_tool()); a.set_stepover(v.into()); } }); }
    { let (w, last) = (weak.clone(), last.clone()); app.on_reset_depth(move || { if let Some(a) = w.upgrade() { a.set_depth(last.borrow()[2].clone().into()); } }); }
    { let (scene, redraw, weak) = (scene.clone(), redraw.clone(), weak.clone());
      app.on_generate(move || {
          let Some(app) = weak.upgrade() else { return };
          if !app.get_valid() { return; }
          match compute(&svg, app.get_mode(), &app.get_tool(), &app.get_stepover(), &app.get_depth()) {
              Ok((new, est)) => { app.set_error("".into()); app.set_estimate(format!("{:.0} s", est).into()); app.set_segments(format!("{}", new.segs.len()).into()); *scene.borrow_mut() = new; redraw(); }
              Err(e) => { app.set_estimate("–".into()); app.set_segments("0".into()); app.set_error(e.into()); scene.borrow_mut().segs.clear(); redraw(); }
          }
      }); }
    redraw();
    refresh(&app, &last);
    app.run().unwrap();
}

#[cfg(test)]
mod tests {
    use super::*;
    const POCKET: i32 = 3;
    const INSIDE: i32 = 2;
    const OUTSIDE: i32 = 1;
    const LINE: i32 = 0;
    fn rect_svg(w: f64, h: f64) -> String {
        format!("<svg xmlns='http://www.w3.org/2000/svg' width='120' height='80' viewBox='0 0 120 80'><rect x='{}' y='{}' width='{w}' height='{h}' fill='none' stroke='black'/></svg>", 60.0 - w / 2.0, 40.0 - h / 2.0)
    }
    #[test]
    fn form_values_drive_the_toolpath() {
        let svg = star_svg();
        let (base, t0) = compute(&svg, POCKET, "3.175", "1.0", "2.0").unwrap();
        let (wide, _) = compute(&svg, POCKET, "3.175", "2.0", "2.0").unwrap();
        let (shallow, t1) = compute(&svg, POCKET, "3,175", "1.0", "1.0").unwrap();
        assert!(wide.segs.len() < base.segs.len(), "larger step-over means fewer rows");
        assert_eq!(base.segs.len(), shallow.segs.len(), "depth passes repeat the same XY moves, which the preview shows once");
        assert!(t1 < t0, "deeper means more passes and more time");
        assert_eq!(base.tool_d, 3.175);
    }
    #[test]
    fn every_mode_makes_a_different_path() {
        let svg = star_svg();
        let n = |m| compute(&svg, m, "3.175", "1.0", "1.0").unwrap().0.segs.len();
        let counts = [n(LINE), n(OUTSIDE), n(INSIDE), n(POCKET)];
        for i in 0..4 { for j in i + 1..4 { assert_ne!(counts[i], counts[j], "modes {i} and {j} gave the same count: {counts:?}"); } }
    }
    #[test]
    fn inside_stays_inside_and_outside_stays_outside_the_design() {
        let svg = rect_svg(80.0, 40.0);
        let max_x = |m| compute(&svg, m, "3.175", "1.0", "1.0").unwrap().0.segs.iter().flat_map(|s| [s.0 .0, s.1 .0]).fold(f64::MIN, f64::max);
        assert!((max_x(LINE) - 40.0).abs() < 0.01);
        assert!((max_x(OUTSIDE) - (40.0 + 1.5875)).abs() < 0.01);
        assert!((max_x(INSIDE) - (40.0 - 1.5875)).abs() < 0.01);
    }
    #[test]
    fn a_tool_that_does_not_fit_is_reported() {
        let svg = rect_svg(6.0, 6.0);
        assert!(compute(&svg, INSIDE, "8", "1", "1").unwrap_err().contains("größer als die Form"));
        assert!(compute(&svg, OUTSIDE, "8", "1", "1").is_ok(), "outside always has room");
    }
    #[test]
    fn bad_input_is_reported() {
        let svg = star_svg();
        assert!(compute(&svg, POCKET, "abc", "1", "1").is_err());
        assert!(compute(&svg, POCKET, "3", "0", "1").is_err());
        assert!(compute(&svg, POCKET, "3", "1", "-1").is_err());
        assert!(compute(&svg, POCKET, "3", "4", "1").is_err(), "step-over above the tool diameter leaves uncut strips");
        assert!(compute(&svg, POCKET, "", "1", "1").is_err());
        assert!(compute(&svg, POCKET, "3", "1", "1e9").is_err());
        assert!(compute(&svg, POCKET, "NaN", "1", "1").is_err());
        // the step-over only matters for a pocket
        assert!(compute(&svg, OUTSIDE, "3", "abc", "1").is_ok());
        assert!(compute(&svg, INSIDE, "3", "abc", "1").is_ok());
        // Linie follows the line itself: tool and step-over are ignored
        assert!(compute(&svg, LINE, "abc", "abc", "1").is_ok());
        assert_eq!(restore_stepover("3", "2"), "2");
        assert_eq!(restore_stepover("1.0", "3.175"), "1.0");
        let e = validate(POCKET, "x", "4", "1").unwrap_err();
        assert!(e.tool.is_some() && e.depth.is_none());
    }
}
