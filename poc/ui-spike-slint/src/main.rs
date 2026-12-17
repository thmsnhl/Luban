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

/// XY polylines of every cutting move (G1 that changes X or Y).
fn cut_segments(tp: &Value) -> Vec<((f64, f64), (f64, f64))> {
    let (mut x, mut y) = (0.0, 0.0);
    let mut out = vec![];
    for c in tp["data"].as_array().unwrap() {
        if c.get("G").is_none() { continue; }
        let nx = c.get("X").and_then(|v| v.as_f64()).unwrap_or(x);
        let ny = c.get("Y").and_then(|v| v.as_f64()).unwrap_or(y);
        if c["G"] == 1 && c.get("Z").is_none() && (nx != x || ny != y) { out.push(((x, y), (nx, ny))); }
        x = nx; y = ny;
    }
    out
}

fn draw(segs: &[((f64, f64), (f64, f64))], w: u32, h: u32, zoom: f64, pan: (f64, f64)) -> tiny_skia::Pixmap {
    use tiny_skia::*;
    let mut pm = Pixmap::new(w, h).unwrap();
    pm.fill(Color::from_rgba8(0xfa, 0xfa, 0xfa, 255));
    // grid every 10 mm
    let base = (w as f64 / 130.0).min(h as f64 / 90.0) * zoom;
    let to = |p: (f64, f64)| ((w as f64 / 2.0 + pan.0 + p.0 * base) as f32, (h as f64 / 2.0 + pan.1 - p.1 * base) as f32);
    let mut grid = PathBuilder::new();
    for i in -7..=7 { let a = to((i as f64 * 10.0, -50.0)); let b = to((i as f64 * 10.0, 50.0)); grid.move_to(a.0, a.1); grid.line_to(b.0, b.1); }
    for j in -5..=5 { let a = to((-70.0, j as f64 * 10.0)); let b = to((70.0, j as f64 * 10.0)); grid.move_to(a.0, a.1); grid.line_to(b.0, b.1); }
    let mut gp = Paint::default(); gp.set_color_rgba8(0xeb, 0xeb, 0xeb, 255); gp.anti_alias = false;
    pm.stroke_path(&grid.finish().unwrap(), &gp, &Stroke { width: 1.0, ..Default::default() }, Transform::identity(), None);
    let mut pb = PathBuilder::new();
    for (a, b) in segs { let (p, q) = (to(*a), to(*b)); pb.move_to(p.0, p.1); pb.line_to(q.0, q.1); }
    if let Some(path) = pb.finish() {
        let mut p = Paint::default(); p.set_color_rgba8(0x0a, 0x0a, 0x0a, 255); p.anti_alias = true;
        pm.stroke_path(&path, &p, &Stroke { width: 1.0, ..Default::default() }, Transform::identity(), None);
    }
    pm
}

fn main() {
    let out = std::env::args().nth(1).unwrap_or_else(|| "spike.png".into());
    let window = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
    slint::platform::set_platform(Box::new(Headless { window: window.clone() })).unwrap();
    window.set_size(PhysicalSize::new(1280, 800));
    let app = App::new().unwrap();

    // toolpath from our crate: a concave star, pocketed with a 3.175 mm end mill
    let star: Vec<String> = (0..10).map(|k| { let r = if k % 2 == 0 { 38.0 } else { 17.0 }; let a = std::f64::consts::PI * k as f64 / 5.0;
        format!("{}{:.2} {:.2}", if k == 0 { "M" } else { "L" }, 60.0 + r * a.cos(), 40.0 + r * a.sin()) }).collect();
    let svg = format!("<svg xmlns='http://www.w3.org/2000/svg' width='120' height='80' viewBox='0 0 120 80'><path d='{} Z' fill='none' stroke='black'/></svg>", star.join(" "));
    let t = Instant::now();
    let s = CncPathSettings { width_mm: 120.0, height_mm: 80.0, target_depth: 1.0, step_down: 1.0, step_over: 1.0, path_type: PathType::Pocket, ..Default::default() };
    let tp = cnc_path_toolpath(&svg, &s).unwrap();
    let toolpath_ms = t.elapsed().as_secs_f64() * 1000.0;
    let segs = cut_segments(&tp);
    app.set_estimate(format!("{:.0} s", tp["estimatedTime"].as_f64().unwrap()).into());
    app.set_segments(format!("{}", segs.len()).into());

    let (cw, ch) = (888u32, 696u32);
    let t = Instant::now();
    let pm = draw(&segs, cw, ch, 1.0, (0.0, 0.0));
    let draw_ms = t.elapsed().as_secs_f64() * 1000.0;
    let mut buf = SharedPixelBuffer::<Rgba8Pixel>::new(cw, ch);
    buf.make_mut_bytes().copy_from_slice(pm.data());
    app.set_preview(slint::Image::from_rgba8_premultiplied(buf));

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
    let t = Instant::now(); let _ = draw(&big, cw, ch, 1.0, (0.0, 0.0)); let big_ms = t.elapsed().as_secs_f64() * 1000.0;
    println!("toolpath {toolpath_ms:.1} ms, {} segments; draw {draw_ms:.1} ms; ui render {ui_ms:.1} ms; 200k segments {big_ms:.1} ms", segs.len());
}
