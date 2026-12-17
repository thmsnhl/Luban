//! UI toolkit spike: the Signal design in Slint, rendering headless with the software renderer.
//! The canvas is drawn by our own code (tiny-skia) and handed to Slint as an image: Slint has no immediate-mode canvas.
use luban_toolpath_poc::cnc::*;
use luban_toolpath_poc::design::{Design, History, Op, Shape};
use luban_toolpath_poc::{raw_subpaths, svg_size_mm, LaserVectorSettings};
use serde_json::Value;
use slint::platform::software_renderer::{MinimalSoftwareWindow, RepaintBufferType, Rgb565Pixel};
use slint::{ComponentHandle, Model, ModelRc, PhysicalSize, Rgba8Pixel, SharedPixelBuffer, VecModel};
use std::cell::RefCell;
use std::rc::Rc;
use std::time::Instant;

mod backdrop;
mod drag;
mod gpreview;
mod cncjob;
mod laser;
mod link;
use drag::{angle_deg, apply as apply_tf, centre, cursor_for, handle_px, hit_handle, rotate_for, scale_for, snap_move, union_bbox, BBox, Handle, Tf, Xf, HANDLES};

slint::include_modules!();

struct Headless { window: Rc<MinimalSoftwareWindow> }
impl slint::platform::Platform for Headless {
    fn create_window_adapter(&self) -> Result<Rc<dyn slint::platform::WindowAdapter>, slint::PlatformError> { Ok(self.window.clone()) }
}

/// The tool footprint (a wide stroke) is only drawn up to this many segments: about 10 ms per 1000 segments (200 ms at
/// 20k, seconds at 200k). Past 20k the centre line drops to a 1 px hairline, which tiny-skia draws on a fast path.
const SWATH_MAX: usize = 3_000;
const MAX_SVG_BYTES: u64 = 10 * 1024 * 1024;
const MAX_SIZE_MM: f64 = 2000.0;

type Pt = (f64, f64);
type Seg = (Pt, Pt);
type Ring = (Vec<Pt>, bool);

// ---------------------------------------------------------------------------------------------------------------
// The document: an SVG and the shapes the toolpath code sees in it

#[derive(Debug)]
struct Doc { svg: String, size: Pt, name: String, design: Rc<Vec<Ring>>, shapes: Design,
    /// Laser layer of each ring in `design`, when the rings follow the shapes and any shape is off layer 1.
    layers: Option<Rc<Vec<u8>>> }
impl Doc {
    /// After the shapes were edited: the SVG text the toolpath code reads and the rings the canvas draws follow them.
    /// During a drag: only the rings the canvas draws follow (writing the SVG text can wait for the end).
    fn sync_view(&mut self) {
        self.design = Rc::new(self.shapes.to_subpaths());
        self.layers = if self.shapes.shapes.iter().any(|s| s.layer > 0) { Some(Rc::new(self.shapes.shapes.iter().flat_map(|s| s.rings.iter().map(move |_| s.layer)).collect())) } else { None };
    }
    /// A freshly loaded file: the rings stay as the SVG reader made them, unless layers are in use (then they follow the shapes).
    fn sync_view_if_layers(&mut self) { if self.shapes.shapes.iter().any(|s| s.layer > 0) { self.sync_view(); } }
    fn sync(&mut self) { self.svg = self.shapes.to_svg(); self.sync_view(); }
}

fn star_doc() -> Doc {
    let star: Vec<String> = (0..10).map(|k| { let r = if k % 2 == 0 { 38.0 } else { 17.0 }; let a = std::f64::consts::PI * k as f64 / 5.0;
        format!("{}{:.2} {:.2}", if k == 0 { "M" } else { "L" }, 60.0 + r * a.cos(), 40.0 + r * a.sin()) }).collect();
    let svg = format!("<svg xmlns='http://www.w3.org/2000/svg' width='120mm' height='80mm' viewBox='0 0 120 80'><path d='{} Z' fill='none' stroke='black'/></svg>", star.join(" "));
    load_doc(&svg, "Beispiel: Stern").unwrap()
}

/// Parse an SVG text into a document. The size comes from the file's own width/height (mm).
fn load_doc(svg: &str, name: &str) -> Result<Doc, String> {
    if svg.len() as u64 > MAX_SVG_BYTES { return Err("Datei ist größer als 10 MB".into()); }
    let size = svg_size_mm(svg).map_err(|_| "Keine gültige SVG-Datei".to_string())?;
    if !(size.0 > 0.0 && size.1 > 0.0) || size.0 > MAX_SIZE_MM || size.1 > MAX_SIZE_MM {
        return Err(format!("Größe {:.0} × {:.0} mm ist nicht plausibel (erlaubt: bis {MAX_SIZE_MM} mm)", size.0, size.1));
    }
    let design = raw_subpaths(svg, &LaserVectorSettings { width_mm: size.0, height_mm: size.1, ..Default::default() }).map_err(|_| "Keine gültige SVG-Datei".to_string())?;
    if design.is_empty() { return Err("Keine Pfade gefunden. Text bitte in Pfade umwandeln.".into()); }
    let shapes = Design::from_svg(svg).map_err(|_| "Keine gültige SVG-Datei".to_string())?;
    let mut doc = Doc { svg: svg.to_string(), size, name: name.to_string(), design: Rc::new(design), shapes, layers: None };
    doc.sync_view_if_layers(); Ok(doc)
}

/// Write the edited design as an SVG in millimetres (curves are saved as the fine polylines the editor works with).
fn save_svg_file(doc: &Doc, path: &std::path::Path) -> Result<(), String> {
    if doc.shapes.shapes.is_empty() { return Err("Nichts zu speichern: das Dokument ist leer".into()); }
    let path = if path.extension().is_none() { path.with_extension("svg") } else { path.to_path_buf() };
    std::fs::write(&path, doc.shapes.to_svg()).map_err(|e| format!("Speichern fehlgeschlagen: {e}"))
}

fn read_svg_file(path: &std::path::Path) -> Result<Doc, String> {
    let meta = std::fs::metadata(path).map_err(|e| format!("Datei nicht lesbar: {e}"))?;
    if meta.len() > MAX_SVG_BYTES { return Err("Datei ist größer als 10 MB".into()); }
    let text = std::fs::read_to_string(path).map_err(|e| format!("Datei nicht lesbar: {e}"))?;
    load_doc(&text, &path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default())
}

// ---------------------------------------------------------------------------------------------------------------
// The form: validation, last valid values

/// Field order: tool diameter, step-over, depth, tab count, tab width, tab height, cutting feed, plunge feed, depth per pass, spindle.
const NAMES: [&str; 10] = ["Werkzeugdurchmesser", "Zustellung seitlich", "Frästiefe", "Stege", "Stegbreite", "Steghöhe", "Vorschub", "Eintauchen", "Tiefe je Durchgang", "Spindel"];
type Errs = [Option<String>; 10];

struct Form { mode: i32, dir: i32, v: [String; 10] }
#[derive(Debug)]
struct Params { tool: f64, stepover: f64, depth: f64, tabs: Tabs, climb: bool, feed: f64, plunge: f64, step_down: f64, spindle: f64 }

fn read_form(app: &App) -> Form {
    Form { mode: app.get_mode(), dir: app.get_dir(),
           v: [app.get_tool().to_string(), app.get_stepover().to_string(), app.get_depth().to_string(),
               app.get_tab_count().to_string(), app.get_tab_width().to_string(), app.get_tab_height().to_string(),
               app.get_feed().to_string(), app.get_plunge().to_string(), app.get_step_down().to_string(), app.get_spindle().to_string()] }
}

/// Parse a form field ("3.175" or "3,175") into a number within [min, max].
fn field(s: &str, min: f64, max: f64) -> Result<f64, String> {
    let v: f64 = s.trim().replace(',', ".").parse().map_err(|_| "keine Zahl".to_string())?;
    if !v.is_finite() { return Err("keine Zahl".into()); }
    if v < min || v > max { return Err(format!("zwischen {min} und {max} mm")); }
    Ok(v)
}

fn count(s: &str) -> Result<usize, String> {
    if s.trim().is_empty() { return Ok(0); } // an empty field means "no tabs"
    let v: usize = s.trim().parse().map_err(|_| "ganze Zahl von 0 bis 50".to_string())?;
    if v > 50 { Err("ganze Zahl von 0 bis 50".into()) } else { Ok(v) }
}

/// Modes: 0 = Linie, 1 = Außen, 2 = Innen, 3 = Tasche. The tool diameter matters from Außen on, the step-over only for
/// a pocket (where it may not exceed the tool diameter: that would leave uncut strips between the rows), tabs only
/// for the three profile modes, and their width and height only when there are any.
fn validate(f: &Form) -> Result<Params, Errs> {
    let mut e: Errs = Default::default();
    let mode = f.mode;
    let tool = if mode >= 1 { field(&f.v[0], 0.1, 25.0).map_err(|m| e[0] = Some(m)).ok() } else { Some(field(&f.v[0], 0.1, 25.0).unwrap_or(3.175)) };
    let depth = field(&f.v[2], 0.05, 50.0).map_err(|m| e[2] = Some(m)).ok();
    let stepover = if mode == 3 {
        match field(&f.v[1], 0.05, 25.0) {
            Ok(v) if tool.map_or(false, |t| v > t) => { e[1] = Some("größer als der Werkzeugdurchmesser".into()); None }
            Ok(v) => Some(v),
            Err(m) => { e[1] = Some(m); None }
        }
    } else { Some(1.0) };
    let n = if mode <= 2 { count(&f.v[3]).map_err(|m| e[3] = Some(m)).ok() } else { Some(0) };
    let (mut tw, mut th) = (Some(4.0), Some(1.0));
    if n.map_or(false, |n| n > 0) {
        tw = field(&f.v[4], 0.5, 50.0).map_err(|m| e[4] = Some(m)).ok();
        th = match field(&f.v[5], 0.1, 50.0) {
            Ok(v) if depth.map_or(false, |d| v >= d) => { e[5] = Some("kleiner als die Frästiefe".into()); None }
            Ok(v) => Some(v),
            Err(m) => { e[5] = Some(m); None }
        };
    }
    let num = |i: usize, min: f64, max: f64, unit: &str, e: &mut Errs| -> Option<f64> {
        let t = f.v[i].trim().replace(',', ".");
        match t.parse::<f64>() { Ok(v) if v.is_finite() && v >= min && v <= max => Some(v), Ok(_) => { e[i] = Some(format!("zwischen {min} und {max}{unit}")); None } Err(_) => { e[i] = Some("keine Zahl".into()); None } }
    };
    let feed = num(6, 10.0, 3000.0, " mm/min", &mut e);
    let plunge = num(7, 10.0, 1000.0, " mm/min", &mut e);
    let step_down = num(8, 0.05, 25.0, " mm", &mut e);
    let spindle = num(9, 1.0, 100.0, " %", &mut e);
    if let (Some(d), Some(sd)) = (depth, step_down) { if d / sd > 200.0 { e[8] = Some("zu viele Durchgänge (über 200): größer wählen".into()); } }
    match (tool, depth, stepover, n, tw, th) {
        (Some(tool), Some(depth), Some(stepover), Some(n), Some(w), Some(h)) if e.iter().all(|x| x.is_none()) =>
            Ok(Params { tool, stepover, depth, tabs: Tabs { count: n, width: w, height: h }, climb: f.dir == 0,
                feed: feed.unwrap(), plunge: plunge.unwrap(), step_down: step_down.unwrap(), spindle: spindle.unwrap() }),
        _ => Err(e),
    }
}

/// Which fields the form shows for this mode (and tab count).
fn visible(mode: i32, tabs_on: bool) -> [bool; 10] { [mode >= 1, mode == 3, true, mode <= 2, mode <= 2 && tabs_on, mode <= 2 && tabs_on, true, true, true, true] }

type Last = RefCell<[String; 10]>; // last valid value of each field

/// Value to put back into the step-over field: the last valid one, but never above the current tool diameter.
fn restore_stepover(last: &str, tool: &str) -> String {
    match (field(last, 0.05, 25.0), field(tool, 0.1, 25.0)) {
        (Ok(l), Ok(t)) if l > t => tool.trim().replace(',', "."),
        _ => last.to_string(),
    }
}
/// Same for the tab height, which must stay below the depth.
fn restore_tab_height(last: &str, depth: &str) -> String {
    match (field(last, 0.1, 50.0), field(depth, 0.05, 50.0)) {
        (Ok(l), Ok(d)) if l >= d => format!("{}", (d / 2.0 * 100.0).floor() / 100.0),
        _ => last.to_string(),
    }
}

/// Mark invalid fields, show the first problem, enable or disable the button, show or hide the tab fields and
/// remember each field's last valid value.
fn refresh(app: &App, last: &Last) {
    let f = read_form(app);
    let tabs_on = count(&f.v[3]).map_or(false, |n| n > 0);
    let vis = visible(f.mode, tabs_on);
    let e = match validate(&f) { Ok(_) => Errs::default(), Err(e) => e };
    {
        let mut l = last.borrow_mut();
        for i in 0..10 {
            let dependency_ok = match i { 1 => e[0].is_none(), 5 => e[2].is_none(), _ => true };
            if vis[i] && e[i].is_none() && dependency_ok { l[i] = f.v[i].clone(); }
        }
    }
    app.set_tabs_active(tabs_on && f.mode <= 2);
    app.set_bad(ModelRc::new(VecModel::from(e.iter().map(|x| x.is_some()).collect::<Vec<_>>())));
    let first = (0..10).find_map(|i| e[i].as_ref().map(|m| format!("{}: {m}", NAMES[i])));
    app.set_error(first.clone().unwrap_or_default().into());
    app.set_valid(first.is_none());
}

fn reset_field(app: &App, last: &Last, i: usize) {
    let l = last.borrow();
    let f = read_form(app);
    let v = match i { 1 => restore_stepover(&l[1], &f.v[0]), 5 => restore_tab_height(&l[5], &f.v[2]), _ => l[i].clone() };
    match i { 0 => app.set_tool(v.into()), 1 => app.set_stepover(v.into()), 2 => app.set_depth(v.into()),
              3 => app.set_tab_count(v.into()), 4 => app.set_tab_width(v.into()), 5 => app.set_tab_height(v.into()),
              6 => app.set_feed(v.into()), 7 => app.set_plunge(v.into()), 8 => app.set_step_down(v.into()), _ => app.set_spindle(v.into()) }
}

// ---------------------------------------------------------------------------------------------------------------
// The form builder: selection, operations, undo

/// The selection (in click order: the first is the base of a subtraction) and the undo history.
struct Editor { sel: Vec<usize>, hist: History<Design> }
impl Editor { fn new() -> Self { Editor { sel: vec![], hist: History::new() } } }

/// A click on the canvas: select the topmost shape under the point. With shift (or ctrl/cmd) it toggles that shape in
/// the selection; without, it replaces the selection, and a click on empty space clears it.
fn click_select(design: &Design, sel: &mut Vec<usize>, p: Pt, additive: bool) {
    match (design.pick(p), additive) {
        (Some(i), true) => { if let Some(k) = sel.iter().position(|&j| j == i) { sel.remove(k); } else { sel.push(i); } }
        (Some(i), false) => { *sel = vec![i]; }
        (None, true) => {}
        (None, false) => sel.clear(),
    }
}

const OPS: [(Op, &str); 4] = [(Op::Union, "Vereinigt"), (Op::Subtract, "Abgezogen"), (Op::Intersect, "Schnittmenge gebildet"), (Op::Xor, "Ausgeschlossen")];

/// Combine the selected shapes. The result replaces them and becomes the new selection. Returns a message for the status line.
fn run_op(doc: &mut Doc, ed: &mut Editor, op: usize) -> Result<String, String> {
    let (op, word) = OPS[op];
    let before = doc.shapes.clone();
    let first = ed.sel.iter().copied().min();
    let picked = ed.sel.clone();
    let report = doc.shapes.apply(op, &picked)?;
    ed.hist.record(before);
    let first = first.unwrap_or(0);
    let start = (0..first).filter(|i| !picked.contains(i)).count();
    ed.sel = (start..start + report.result_shapes).collect();
    doc.sync();
    let mut msg = if report.result_shapes == 0 { format!("{word}: nichts übrig") } else { format!("{word}: {} Form{}", report.result_shapes, if report.result_shapes == 1 { "" } else { "en" }) };
    if report.slivers_dropped > 0 { msg += &format!(" · {} Splitter unter 0,01 mm² entfernt", report.slivers_dropped); }
    Ok(msg)
}

fn set_layer_selected(doc: &mut Doc, ed: &mut Editor, layer: u8) -> bool {
    if ed.sel.is_empty() || ed.sel.iter().all(|&i| doc.shapes.shapes.get(i).map_or(true, |s| s.layer == layer)) { return false; }
    ed.hist.record(doc.shapes.clone());
    doc.shapes.set_layer(&ed.sel, layer);
    doc.sync(); true
}

fn delete_selected(doc: &mut Doc, ed: &mut Editor) -> bool {
    if ed.sel.is_empty() { return false; }
    ed.hist.record(doc.shapes.clone());
    let sel = std::mem::take(&mut ed.sel);
    let mut i = 0; doc.shapes.shapes.retain(|_| { i += 1; !sel.contains(&(i - 1)) });
    doc.sync(); true
}

/// Copies of the selected shapes, 5 mm right and up of the originals; the copies become the selection.
fn duplicate_selected(doc: &mut Doc, ed: &mut Editor) -> bool {
    let mut sel = ed.sel.clone(); sel.sort_unstable(); sel.dedup();
    let copies: Vec<_> = sel.iter().filter_map(|&i| doc.shapes.shapes.get(i)).map(|s| s.translate(5.0, 5.0)).collect();
    if copies.is_empty() { return false; }
    ed.hist.record(doc.shapes.clone());
    let first = doc.shapes.shapes.len();
    doc.shapes.shapes.extend(copies);
    ed.sel = (first..doc.shapes.shapes.len()).collect();
    doc.sync(); true
}

/// Move every selected shape so its edge (or centre) lines up with the same edge of the whole selection's box.
/// kind: 0 left, 1 centre, 2 right, 3 top, 4 middle, 5 bottom (Y points up).
fn align_selected(doc: &mut Doc, ed: &mut Editor, kind: i32) -> bool {
    if ed.sel.len() < 2 { return false; }
    let boxes: Vec<(usize, BBox)> = ed.sel.iter().filter_map(|&i| doc.shapes.shapes.get(i).map(|s| (i, s.bbox()))).collect();
    let Some(all) = union_bbox(boxes.iter().map(|b| b.1)) else { return false };
    let moves: Vec<(usize, f64, f64)> = boxes.iter().map(|&(i, b)| match kind {
        0 => (i, all.0 - b.0, 0.0), 1 => (i, (all.0 + all.2) / 2.0 - (b.0 + b.2) / 2.0, 0.0), 2 => (i, all.2 - b.2, 0.0),
        3 => (i, 0.0, all.3 - b.3), 4 => (i, 0.0, (all.1 + all.3) / 2.0 - (b.1 + b.3) / 2.0), _ => (i, 0.0, all.1 - b.1) }).collect();
    if moves.iter().all(|m| m.1.abs() < 1e-9 && m.2.abs() < 1e-9) { return false; }
    ed.hist.record(doc.shapes.clone());
    for (i, dx, dy) in moves { doc.shapes.shapes[i] = doc.shapes.shapes[i].translate(dx, dy); }
    doc.sync(); true
}

fn undo_redo(doc: &mut Doc, ed: &mut Editor, redo: bool) -> bool {
    let now = doc.shapes.clone();
    let Some(prev) = (if redo { ed.hist.redo(now) } else { ed.hist.undo(now) }) else { return false };
    doc.shapes = prev; ed.sel.clear(); doc.sync(); true
}

/// A number from a field ("12.5" or "12,5") within [min, max]; the error names the field.
fn num(s: &str, name: &str, min: f64, max: f64, unit: &str) -> Result<f64, String> {
    let v: f64 = s.trim().replace(',', ".").parse().map_err(|_| format!("{name}: keine Zahl"))?;
    if !v.is_finite() || v < min || v > max { return Err(format!("{name}: zwischen {min} und {max}{unit} erwartet")); }
    Ok(v)
}

/// Add a new shape (0 rectangle, 1 circle with `w` as its diameter, 2 slot) centred at (x, y) and select it.
/// kind 0 rectangle (corner radius `r`, 0 = square corners, at most half the short side = a slot), 1 circle.
fn add_shape(doc: &mut Doc, ed: &mut Editor, kind: i32, w: f64, h: f64, x: f64, y: f64, r: f64) -> String {
    let shape = match kind { 1 => Shape::ellipse(x, y, w / 2.0, w / 2.0), _ if r > 0.0 => Shape::rounded_rect(x, y, w, h, r.min(w.min(h) / 2.0)), _ => Shape::rect(x, y, w, h) };
    ed.hist.record(doc.shapes.clone());
    doc.shapes.shapes.push(shape);
    ed.sel = vec![doc.shapes.shapes.len() - 1];
    doc.sync();
    (if kind == 1 { "Kreis" } else if r > 0.0 { "Abgerundetes Rechteck" } else { "Rechteck" }).to_string() + " hinzugefügt"
}

enum Xform { Move(f64, f64), Rotate(f64), Scale(f64), MirrorH, MirrorV }

/// Move, rotate, scale or mirror the selected shapes. Rotation, scaling and mirroring work about the middle of the
/// selection's bounding box, so a group keeps its arrangement.
fn transform_selected(doc: &mut Doc, ed: &mut Editor, t: Xform) -> bool {
    if ed.sel.is_empty() { return false; }
    let (mut x0, mut y0, mut x1, mut y1) = (f64::MAX, f64::MAX, f64::MIN, f64::MIN);
    for &i in &ed.sel { if let Some(sh) = doc.shapes.shapes.get(i) { let b = sh.bbox(); x0 = x0.min(b.0); y0 = y0.min(b.1); x1 = x1.max(b.2); y1 = y1.max(b.3); } }
    let c = ((x0 + x1) / 2.0, (y0 + y1) / 2.0);
    ed.hist.record(doc.shapes.clone());
    for &i in &ed.sel.clone() {
        let Some(sh) = doc.shapes.shapes.get(i) else { continue };
        doc.shapes.shapes[i] = match t { Xform::Move(dx, dy) => keep_corners(sh, sh.translate(dx, dy)), Xform::Rotate(d) => sh.rotate(c, d), Xform::Scale(f) => keep_corners(sh, sh.scale(c, f, f)),
            Xform::MirrorH => keep_corners(sh, sh.mirror(c, true)), Xform::MirrorV => keep_corners(sh, sh.mirror(c, false)) };
    }
    doc.sync(); true
}

/// The selected shapes as rings for the canvas; the flag marks the base (first selected).
fn selection_rings(doc: &Doc, sel: &[usize]) -> Vec<(bool, Vec<Vec<Pt>>)> {
    sel.iter().enumerate().filter_map(|(k, &i)| doc.shapes.shapes.get(i).map(|s| (k == 0, s.rings.clone()))).collect()
}

fn sel_bbox(d: &Design, sel: &[usize]) -> Option<BBox> { union_bbox(sel.iter().filter_map(|&i| d.shapes.get(i)).map(|s| s.bbox())) }
fn originals(d: &Design, sel: &[usize]) -> Vec<(usize, Shape)> { sel.iter().filter_map(|&i| d.shapes.get(i).map(|s| (i, s.clone()))).collect() }

/// What the pointer is doing between press and release.
enum Kind { Move { start: Pt }, Scale { h: Handle, bb: BBox }, Rotate { about: Pt, start: f64 } }
enum Drag {
    Idle,
    /// Pressed but not moved far yet: a click, a pan or a move, depending on what comes next.
    Pending { down: Pt, down_mm: Pt, hit: Option<usize>, additive: bool },
    Pan { last: Pt },
    /// Shift-drag on empty space: a box that selects every shape it touches (added to what was selected before).
    Band { start: Pt, cur: Pt, base: Vec<usize> },
    Shapes { before: Design, orig: Vec<(usize, Shape)>, kind: Kind, changed: bool },
}

/// Layer shown in the "Ebene" switch: that of the selection, or of its first shape when they differ.
fn show_layer(app: &App, doc: &Doc, ed: &Editor) {
    let l = ed.sel.first().and_then(|&i| doc.shapes.shapes.get(i)).map_or(0, |s| s.layer as i32);
    app.set_sel_layer(l);
    let r = if ed.sel.len() == 1 { doc.shapes.shapes.get(ed.sel[0]).and_then(corner_radius) } else { None };
    app.set_sel_round(r.is_some());
    if let Some(r) = r { app.set_sel_r(format!("{}", (r * 100.0).round() / 100.0).into()); }
}

/// The corner radius of a shape that is a plain or rounded rectangle (as made by "Neue Form"), else None.
/// Found from the outline itself, so it also works after a file is saved and loaded or the shape was moved.
fn corner_radius(sh: &Shape) -> Option<f64> {
    if !sh.closed || sh.rings.len() != 1 || sh.rings[0].len() < 4 { return None; }
    let pts = &sh.rings[0];
    let (x0, y0, x1, y1) = sh.bbox(); let (w, h) = (x1 - x0, y1 - y0);
    if w < 1e-6 || h < 1e-6 { return None; }
    let left: Vec<f64> = pts.iter().filter(|p| (p.0 - x0).abs() < 1e-6).map(|p| p.1).collect();
    if left.len() < 2 { return None; }
    let ext = left.iter().cloned().fold(f64::MIN, f64::max) - left.iter().cloned().fold(f64::MAX, f64::min);
    let r = ((h - ext) / 2.0).max(0.0);
    let cand = Shape::rounded_rect((x0 + x1) / 2.0, (y0 + y1) / 2.0, w, h, r);
    let cp = &cand.rings[0];
    if cp.len() != pts.len() || !cp.iter().all(|c| pts.iter().any(|p| (p.0 - c.0).abs() < 1e-6 && (p.1 - c.1).abs() < 1e-6)) { return None; }
    Some(if r < 1e-6 { 0.0 } else { r })
}

/// After an axis-aligned change (move, scale, mirror) a rounded rectangle is rebuilt from its new box with the same
/// corner radius, so resizing changes width and height but never squashes the corners. Other shapes pass through.
fn keep_corners(before: &Shape, after: Shape) -> Shape {
    match corner_radius(before) {
        Some(r) if r > 0.0 => {
            let (x0, y0, x1, y1) = after.bbox();
            if x1 - x0 < 1e-6 || y1 - y0 < 1e-6 { return after; }
            let mut n = Shape::rounded_rect((x0 + x1) / 2.0, (y0 + y1) / 2.0, x1 - x0, y1 - y0, r); n.layer = after.layer; n
        }
        _ => after,
    }
}

/// Give the selected rectangle new corner radius, keeping its size, place and layer. One undo step.
fn set_corner_radius(doc: &mut Doc, ed: &mut Editor, r: f64) -> bool {
    let [i] = ed.sel[..] else { return false };
    let Some(sh) = doc.shapes.shapes.get(i) else { return false };
    if corner_radius(sh).is_none() { return false; }
    let (x0, y0, x1, y1) = sh.bbox(); let layer = sh.layer;
    let mut new = Shape::rounded_rect((x0 + x1) / 2.0, (y0 + y1) / 2.0, x1 - x0, y1 - y0, r);
    new.layer = layer;
    if new == *sh { return false; }
    ed.hist.record(doc.shapes.clone());
    doc.shapes.shapes[i] = new; doc.sync(); true
}

/// The layer list on the left: one row per shape; only touched when something in it changed.
fn set_rows(app: &App, d: &Doc, e: &Editor, cache: &RefCell<Vec<(String, String, bool, i32)>>) {
    let rows: Vec<(String, String, bool, i32)> = d.shapes.shapes.iter().enumerate().map(|(i, sh)| (format!("Form {}", i + 1),
        if !sh.closed { "Linie".to_string() } else if sh.rings.len() > 1 { format!("Fläche mit {} {}", sh.rings.len() - 1, if sh.rings.len() == 2 { "Loch" } else { "Löchern" }) } else { "Fläche".to_string() },
        e.sel.contains(&i), sh.layer as i32)).collect();
    if *cache.borrow() == rows { return; }
    let model: Vec<ShapeRow> = rows.iter().map(|(n, dt, sl, l)| ShapeRow { name: n.as_str().into(), detail: dt.as_str().into(), selected: *sl, layer: *l }).collect();
    app.set_shape_rows(slint::ModelRc::new(slint::VecModel::from(model)));
    *cache.borrow_mut() = rows;
}

fn show_edit(app: &App, ed: &Editor, msg: &str) {
    let n = ed.sel.len();
    let text = if !msg.is_empty() { msg.to_string() } else { match n {
        0 => "Form anklicken · Umschalt-Klick wählt mehrere".into(),
        1 => "1 Form gewählt".into(),
        _ => format!("{n} Formen gewählt · Basis: die zuerst gewählte"),
    } };
    app.set_sel_text(text.into());
    app.set_sel_count(n as i32);
    app.set_can_undo(ed.hist.can_undo());
    app.set_can_redo(ed.hist.can_redo());
}

// ---------------------------------------------------------------------------------------------------------------
// The toolpath and what the canvas shows

/// Everything the canvas shows: the design, the tool path (cuts, holding tabs, rapid moves) and the tool footprint.
#[derive(Debug)]
struct Scene { design: Rc<Vec<Ring>>, layers: Option<Rc<Vec<u8>>>, colours: bool, cuts: Vec<Seg>, tabs: Vec<Seg>, rapids: Vec<Seg>, tool_d: f64, size: Pt, mode: i32,
    /// Laser preview: burns are drawn in the laser colour, an image shows as its burn bitmap placed on the canvas (mm rectangle).
    laser: bool, bitmap: Option<(Rc<tiny_skia::Pixmap>, BBox)> }
impl Scene { fn empty(size: Pt) -> Self { Scene { design: Rc::new(vec![]), layers: None, colours: false, cuts: vec![], tabs: vec![], rapids: vec![], tool_d: 3.175, size, mode: 3, laser: false, bitmap: None } } }

/// Split the toolpath into cutting moves, tab stretches and rapid moves (all XY). Every depth pass repeats the same XY
/// moves, so only the deepest pass is shown; inside it, a stretch where the tool rides above the pass depth is a
/// holding tab.
fn toolpath_segments(tp: &Value) -> (Vec<Seg>, Vec<Seg>, Vec<Seg>) {
    let (mut x, mut y, mut z, mut floor) = (0.0f64, 0.0f64, 80.0f64, 0.0f64);
    let key = |a: Pt, b: Pt| ((a.0 * 1e4).round() as i64, (a.1 * 1e4).round() as i64, (b.0 * 1e4).round() as i64, (b.1 * 1e4).round() as i64);
    let mut cuts: Vec<(Seg, f64, f64)> = vec![]; // segment, Z while cutting, depth of its pass
    let mut rapid_seen = std::collections::HashSet::new();
    let mut rapids = vec![];
    for c in tp["data"].as_array().unwrap() {
        let Some(g) = c.get("G").and_then(|g| g.as_u64()) else { continue };
        let (has_x, has_y, has_z) = (c.get("X").is_some(), c.get("Y").is_some(), c.get("Z").is_some());
        let nx = c.get("X").and_then(|v| v.as_f64()).unwrap_or(x);
        let ny = c.get("Y").and_then(|v| v.as_f64()).unwrap_or(y);
        let nz = c.get("Z").and_then(|v| v.as_f64()).unwrap_or(z);
        if g == 1 && has_z && !has_x && !has_y && z >= 0.0 { floor = nz; } // plunge from above the stock: this pass's depth
        if nx != x || ny != y {
            let (a, b) = ((x, y), (nx, ny));
            if g == 1 && !has_z { cuts.push(((a, b), z, floor)); }
            else if g == 0 && rapid_seen.insert(key(a, b)) { rapids.push((a, b)); }
        }
        x = nx; y = ny; z = nz;
    }
    let deepest = cuts.iter().map(|c| c.2).fold(f64::MAX, f64::min);
    let mut seen = std::collections::HashSet::new();
    let (mut full, mut tabs) = (vec![], vec![]);
    for (seg, z, f) in cuts {
        if f > deepest + 1e-6 || !seen.insert(key(seg.0, seg.1)) { continue; }
        if z > f + 1e-6 { tabs.push(seg); } else { full.push(seg); }
    }
    (full, tabs, rapids)
}

/// Run our CNC toolpath for the form values. Returns the scene and the time estimate in s.
fn compute(doc: &Doc, f: &Form) -> Result<(Scene, f64), String> { compute_full(doc, f).map(|(s, e, _, _)| (s, e)) }

/// The same, with the toolpath and settings the G-code is made from.
fn compute_full(doc: &Doc, f: &Form) -> Result<(Scene, f64, Value, CncPathSettings), String> {
    let p = validate(f).map_err(|e| (0..10).find_map(|i| e[i].as_ref().map(|m| format!("{}: {m}", NAMES[i]))).unwrap_or_default())?;
    let path_type = match f.mode { 0 => PathType::Path, 1 => PathType::Outline, 2 => PathType::Inside, _ => PathType::Pocket };
    let direction = if f.mode == 1 || f.mode == 2 { if p.climb { Direction::Climb } else { Direction::Conventional } } else { Direction::Native };
    let s = CncPathSettings { width_mm: doc.size.0, height_mm: doc.size.1, target_depth: p.depth, step_down: p.step_down, work_speed: p.feed, plunge_speed: p.plunge, spindle_percent: p.spindle, step_over: p.stepover,
        tool_diameter: p.tool, path_type, direction, tabs: p.tabs, islands: true, ..Default::default() };
    let tp = cnc_path_toolpath(&doc.svg, &s).map_err(|e| format!("{e:?}"))?;
    let (cuts, tabs, rapids) = toolpath_segments(&tp);
    if cuts.is_empty() && tabs.is_empty() {
        return Err(match f.mode { 2 => "Werkzeug ist größer als die Form: innen nicht fräsbar".into(), 3 => "Werkzeug ist größer als die Form: keine Tasche".into(), _ => "Kein Werkzeugweg erzeugt".into() });
    }
    Ok((Scene { design: doc.design.clone(), layers: None, colours: false, cuts, tabs, rapids, tool_d: p.tool, size: doc.size, mode: f.mode, laser: false, bitmap: None }, tp["estimatedTime"].as_f64().unwrap_or(0.0), tp, s))
}

// ---------------------------------------------------------------------------------------------------------------
// Laser mode

type LLast = RefCell<[String; 17]>;

fn read_lform(app: &App) -> laser::LForm {
    laser::LForm { mode: app.get_l_mode(), img_mode: app.get_l_img_mode(), invert: app.get_l_invert(),
        v: [app.get_l_power(), app.get_l_speed(), app.get_l_passes(), app.get_l_focus(), app.get_l_interval(), app.get_l_threshold(), app.get_l_width(), app.get_l_x(), app.get_l_y(), app.get_l_angle(), app.get_l_cell(),
            app.get_l_power2(), app.get_l_speed2(), app.get_l_passes2(), app.get_l_power3(), app.get_l_speed3(), app.get_l_passes3()].map(|s| s.to_string()),
        layers_used: { let u = app.get_l_used(); let g = |i| u.row_data(i).unwrap_or(false); [g(0), g(1), g(2)] } }
}
fn set_lfield(app: &App, i: usize, v: String) {
    match i { 0 => app.set_l_power(v.into()), 1 => app.set_l_speed(v.into()), 2 => app.set_l_passes(v.into()), 3 => app.set_l_focus(v.into()), 4 => app.set_l_interval(v.into()),
              5 => app.set_l_threshold(v.into()), 6 => app.set_l_width(v.into()), 7 => app.set_l_x(v.into()), 8 => app.set_l_y(v.into()), 9 => app.set_l_angle(v.into()), 10 => app.set_l_cell(v.into()),
              11 => app.set_l_power2(v.into()), 12 => app.set_l_speed2(v.into()), 13 => app.set_l_passes2(v.into()), 14 => app.set_l_power3(v.into()), 15 => app.set_l_speed3(v.into()), _ => app.set_l_passes3(v.into()) }
}
fn first_lerror(e: &laser::Errs) -> Option<String> { (0..17).find_map(|i| e[i].as_ref().map(|m| format!("{}: {m}", laser::NAMES[i]))) }

/// Which laser layers hold shapes (layer 1 counts as used when nothing else is, so its fields always show).
fn layers_used(doc: &Doc) -> [bool; 3] {
    let mut u = [false; 3];
    for sh in &doc.shapes.shapes { u[(sh.layer as usize).min(2)] = true; }
    if !u.iter().any(|&b| b) { u[0] = true; }
    u
}
/// Tell the form which layers are in use; true if that changed (the form must then be checked again).
fn push_layers(app: &App, doc: &Doc) -> bool {
    let u = layers_used(doc);
    let old = app.get_l_used();
    let same = (0..3).all(|i| old.row_data(i) == Some(u[i]));
    if !same { app.set_l_used(ModelRc::new(VecModel::from(u.to_vec()))); }
    !same
}

/// The laser form's twin of [`refresh`]: mark bad fields, enable or disable the button, remember last valid values.
fn refresh_laser(app: &App, last: &LLast) {
    let f = read_lform(app);
    let many = f.v[2].trim().parse::<usize>().map_or(false, |n| n > 1 && n <= 20);
    let vis = laser::visible(f.mode, f.img_mode, many, f.layers_used);
    let e = match laser::validate(&f) { Ok(_) => Default::default(), Err(e) => e };
    { let mut l = last.borrow_mut(); for i in 0..17 { if vis[i] && e[i].is_none() { l[i] = f.v[i].clone(); } } }
    app.set_l_many(many);
    app.set_l_bad(ModelRc::new(VecModel::from((0..17).map(|i| e[i].is_some()).collect::<Vec<_>>())));
    let first = first_lerror(&e);
    app.set_error(first.clone().unwrap_or_default().into());
    app.set_valid(first.is_none());
}
fn reset_lfield(app: &App, last: &LLast, i: usize) { let v = last.borrow()[i].clone(); set_lfield(app, i, v); }

/// The burn bitmap as a small picture for the canvas: blocks of the grid are averaged so a 25-million-cell bitmap stays light.
fn preview_pixmap(b: &laser::Bitmap) -> tiny_skia::Pixmap {
    let step = (b.nx.max(b.ny) as f64 / 1600.0).ceil().max(1.0) as usize;
    let (w, h) = (b.nx.div_ceil(step), b.ny.div_ceil(step));
    let mut pm = tiny_skia::Pixmap::new(w as u32, h as u32).unwrap();
    for by in 0..h { for bx in 0..w {
        let (mut n, mut tot) = (0usize, 0usize);
        for y in by * step..((by + 1) * step).min(b.ny) { for x in bx * step..((bx + 1) * step).min(b.nx) { tot += 1; if b.burn[y * b.nx + x] { n += 1; } } }
        let a = (n as f64 / tot.max(1) as f64 * 235.0).round() as u8;
        let c = |v: u8| ((v as u32 * a as u32 + 127) / 255) as u8; // premultiplied
        pm.pixels_mut()[by * w + bx] = tiny_skia::PremultipliedColorU8::from_rgba(c(0x9a), c(0x34), c(0x12), a).unwrap();
    } }
    pm
}

fn load_image(path: &std::path::Path) -> Result<(String, image::DynamicImage), String> {
    let meta = std::fs::metadata(path).map_err(|e| format!("Datei nicht lesbar: {e}"))?;
    if meta.len() > 30 * 1024 * 1024 { return Err("Bild ist größer als 30 MB".into()); }
    let mut r = image::ImageReader::open(path).map_err(|e| format!("Datei nicht lesbar: {e}"))?.with_guessed_format().map_err(|e| format!("Datei nicht lesbar: {e}"))?;
    let mut lim = image::Limits::default(); lim.max_image_width = Some(12_000); lim.max_image_height = Some(12_000); lim.max_alloc = Some(1 << 29);
    r.limits(lim);
    let img = r.decode().map_err(|_| "Keine gültige Bilddatei (PNG oder JPEG)".to_string())?;
    Ok((path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(), img))
}

/// Plan the laser job for the form and build what the canvas shows.
fn compute_laser(doc: &Doc, img: Option<&(String, image::DynamicImage)>, f: &laser::LForm) -> Result<(Scene, laser::LaserPlan, laser::LParams), String> {
    let p = laser::validate(f).map_err(|e| first_lerror(&e).unwrap_or_default())?;
    let plan = match f.mode {
        laser::IMAGE => {
            let (_, im) = img.ok_or("Erst ein Bild öffnen (Datei › Bild öffnen …)")?;
            laser::plan_image(im, &p, f.img_mode, f.invert)?
        }
        laser::FILL => {
            let shapes: Vec<Vec<Vec<Pt>>> = doc.shapes.shapes.iter().filter(|sh| sh.closed).map(|sh| sh.rings.clone()).collect();
            laser::plan_fill(&shapes, doc.size, &p)?
        }
        _ if doc.shapes.shapes.iter().any(|sh| sh.layer > 0) => {
            // one SVG per used layer, in layer order
            let svgs: Vec<(usize, String)> = (0..3).filter_map(|k| {
                let shapes: Vec<_> = doc.shapes.shapes.iter().filter(|sh| sh.layer as usize == k).cloned().collect();
                if shapes.is_empty() { None } else { Some((k, Design { size: doc.size, shapes }.to_svg())) }
            }).collect();
            laser::plan_layers(&svgs, doc.size, &p)?
        }
        _ => laser::plan_vector(&doc.svg, doc.size, &p)?,
    };
    let mut s = Scene::empty(doc.size);
    s.laser = true; s.mode = 10; s.tool_d = 0.0; s.cuts = plan.cuts.clone(); s.rapids = plan.rapids.clone();
    if f.mode != laser::IMAGE { s.design = doc.design.clone(); s.layers = doc.layers.clone(); s.colours = true; }
    if let Some(b) = &plan.bitmap { s.bitmap = Some((Rc::new(preview_pixmap(b)), b.rect)); }
    Ok((s, plan, p))
}

/// 45 s, 12 min 30 s, 2 h 05 min: the estimate in words a person reads.
fn human_duration(secs: f64) -> String {
    let t = secs.max(0.0).round() as u64;
    let (h, m, s) = (t / 3600, (t % 3600) / 60, t % 60);
    if h > 0 { format!("{h} h {m:02} min") } else if m > 0 { format!("{m} min {s:02} s") } else { format!("{s} s") }
}

fn show(app: &App, scene: &Scene, est: f64) {
    app.set_estimate(human_duration(est).into());
    app.set_segments(format!("{}", scene.cuts.len() + scene.tabs.len()).into());
    app.set_seg_unit("Segmente".into());
}

/// Pixels per mm at zoom 1: the document plus a 10 mm margin fits the canvas.
fn fit(size: Pt, w: u32, h: u32) -> f64 { (w as f64 / (size.0 + 20.0)).min(h as f64 / (size.1 + 20.0)) }

/// Drawn on top of the design: the selection's box with its handles, and snapping guide lines.
#[derive(Default, Clone)]
struct Overlay { handles: Option<BBox>, guides: Vec<(bool, f64)>, band: Option<BBox>, dark: bool }

fn draw(scene: &Scene, sel: &[(bool, Vec<Vec<Pt>>)], ov: &Overlay, w: u32, h: u32, zoom: f64, pan: Pt, px: f32, rapids: bool, back: Option<&BackView>) -> tiny_skia::Pixmap {
    use tiny_skia::*;
    let mut pm = Pixmap::new(w, h).unwrap();
    let dark = ov.dark;
    let ac: (u8, u8, u8) = if dark { (0x8f, 0xa6, 0xcc) } else { (0x5b, 0x6f, 0x8f) };
    if dark { pm.fill(Color::from_rgba8(0x14, 0x14, 0x14, 255)); } else { pm.fill(Color::from_rgba8(0xfa, 0xfa, 0xfa, 255)); }
    let base = fit(scene.size, w, h) * zoom; // pixels per mm
    let to = |p: Pt| ((w as f64 / 2.0 + pan.0 + p.0 * base) as f32, (h as f64 / 2.0 + pan.1 - p.1 * base) as f32);
    // a photo underneath everything
    if let Some(b) = back {
        let (tl, br) = (to((b.rect.0, b.rect.3)), to((b.rect.2, b.rect.1)));
        let (sx, sy) = ((br.0 - tl.0) / b.pm.width() as f32, (br.1 - tl.1) / b.pm.height() as f32);
        pm.draw_pixmap(0, 0, b.pm.as_ref().as_ref(), &PixmapPaint { opacity: b.alpha, quality: FilterQuality::Bilinear, ..Default::default() }, Transform::from_row(sx, 0.0, 0.0, sy, tl.0, tl.1), None);
    }
    // grid every 10 mm over the document and its margin
    let (gx, gy) = (((scene.size.0 / 2.0 + 10.0) / 10.0).ceil() as i32, ((scene.size.1 / 2.0 + 10.0) / 10.0).ceil() as i32);
    let mut grid = PathBuilder::new();
    for i in -gx..=gx { let a = to((i as f64 * 10.0, -gy as f64 * 10.0)); let b = to((i as f64 * 10.0, gy as f64 * 10.0)); grid.move_to(a.0, a.1); grid.line_to(b.0, b.1); }
    for j in -gy..=gy { let a = to((-gx as f64 * 10.0, j as f64 * 10.0)); let b = to((gx as f64 * 10.0, j as f64 * 10.0)); grid.move_to(a.0, a.1); grid.line_to(b.0, b.1); }
    let mut gp = Paint::default(); if dark { gp.set_color_rgba8(0x23, 0x23, 0x25, 255) } else { gp.set_color_rgba8(0xeb, 0xeb, 0xeb, 255) }; gp.anti_alias = false;
    if let Some(g) = grid.finish() { pm.stroke_path(&g, &gp, &Stroke { width: 1.0, ..Default::default() }, Transform::identity(), None); }
    // the design: closed shapes filled light grey (holes stay empty), every outline in a darker grey;
    // with laser layers in use, layers 2 and 3 are tinted red and blue
    let tint: [([u8; 3], [u8; 3]); 3] = if dark { [([0x2a, 0x2a, 0x2c], [0x7a, 0x7a, 0x80]), ([0x4a, 0x24, 0x20], [0xf0, 0x61, 0x4a]), ([0x1f, 0x2f, 0x4f], [0x5b, 0x8d, 0xef])] } else { [([0xec, 0xec, 0xec], [0x8a, 0x8a, 0x8a]), ([0xf8, 0xdc, 0xd6], [0xd9, 0x38, 0x1e]), ([0xd9, 0xe4, 0xf8], [ac.0, ac.1, ac.2])] };
    let coloured = scene.colours && scene.layers.is_some();
    let mut fill: [PathBuilder; 3] = [PathBuilder::new(), PathBuilder::new(), PathBuilder::new()];
    let mut line: [PathBuilder; 3] = [PathBuilder::new(), PathBuilder::new(), PathBuilder::new()];
    for (n, (pts, closed)) in scene.design.iter().enumerate() {
        if pts.len() < 2 { continue; }
        let l = if coloured { scene.layers.as_ref().and_then(|v| v.get(n)).map_or(0, |&l| (l as usize).min(2)) } else { 0 };
        let b = if *closed && pts.len() >= 3 { &mut fill[l] } else { &mut line[l] };
        let p0 = to(pts[0]); b.move_to(p0.0, p0.1);
        for q in &pts[1..] { let q = to(*q); b.line_to(q.0, q.1); }
        if *closed { b.close(); }
    }
    for l in 0..3 {
        let mut dp = Paint::default(); dp.set_color_rgba8(tint[l].0[0], tint[l].0[1], tint[l].0[2], 255); dp.anti_alias = true;
        let mut op = Paint::default(); op.set_color_rgba8(tint[l].1[0], tint[l].1[1], tint[l].1[2], 255); op.anti_alias = true;
        let (f, ln) = (std::mem::replace(&mut fill[l], PathBuilder::new()), std::mem::replace(&mut line[l], PathBuilder::new()));
        for (path, filled) in [(f.finish(), true), (ln.finish(), false)] {
            if let Some(path) = path {
                if filled { pm.fill_path(&path, &dp, FillRule::EvenOdd, Transform::identity(), None); }
                pm.stroke_path(&path, &op, &Stroke { width: 1.5 * px, ..Default::default() }, Transform::identity(), None);
            }
        }
    }
    // corners marked on the photo: a polygon through them and a numbered-by-size dot each (the first is the smallest)
    if let Some(b) = back {
        let mut pb = PathBuilder::new();
        for (i, q) in b.dots.iter().enumerate() { let p = to(*q); if i == 0 { pb.move_to(p.0, p.1) } else { pb.line_to(p.0, p.1) } }
        if b.dots.len() == 4 { pb.close(); }
        let mut mp = Paint::default(); mp.set_color_rgba8(0xd9, 0x1e, 0x8c, 255); mp.anti_alias = true;
        if let Some(path) = pb.finish() { pm.stroke_path(&path, &mp, &Stroke { width: 1.5 * px, ..Default::default() }, Transform::identity(), None); }
        for (i, q) in b.dots.iter().enumerate() {
            let p = to(*q); let mut c = PathBuilder::new(); c.push_circle(p.0, p.1, (3.0 + 1.5 * i as f32) * px);
            if let Some(path) = c.finish() { pm.fill_path(&path, &mp, FillRule::Winding, Transform::identity(), None); }
        }
    }
    // the selection: translucent blue fill; the base shape (first selected) with a solid outline, the others dashed
    for (base, rings) in sel {
        let mut pb = PathBuilder::new();
        for r in rings { if r.len() < 3 { continue; } let p0 = to(r[0]); pb.move_to(p0.0, p0.1); for q in &r[1..] { let q = to(*q); pb.line_to(q.0, q.1); } pb.close(); }
        let Some(path) = pb.finish() else { continue };
        let mut f = Paint::default(); f.set_color_rgba8(ac.0, ac.1, ac.2, if *base { 56 } else { 32 }); f.anti_alias = true;
        pm.fill_path(&path, &f, FillRule::EvenOdd, Transform::identity(), None);
        let mut o = Paint::default(); o.set_color_rgba8(ac.0, ac.1, ac.2, 255); o.anti_alias = true;
        let stroke = Stroke { width: 2.5 * px, dash: if *base { None } else { StrokeDash::new(vec![6.0 * px, 4.0 * px], 0.0) }, ..Default::default() };
        pm.stroke_path(&path, &o, &stroke, Transform::identity(), None);
    }
    // the selection's box, its eight grips and the rotation knob
    if let Some(bb) = ov.handles {
        let xf = Xf { w: w as f64, h: h as f64, base, pan };
        let (a, b) = (to((bb.0, bb.3)), to((bb.2, bb.1)));
        let mut rect = PathBuilder::new(); rect.move_to(a.0, a.1); rect.line_to(b.0, a.1); rect.line_to(b.0, b.1); rect.line_to(a.0, b.1); rect.close();
        let mut blue = Paint::default(); blue.set_color_rgba8(ac.0, ac.1, ac.2, 255); blue.anti_alias = true;
        let mut white = Paint::default(); white.set_color_rgba8(0xff, 0xff, 0xff, 255); white.anti_alias = true;
        if let Some(r) = rect.finish() { pm.stroke_path(&r, &blue, &Stroke { width: 1.0 * px, dash: StrokeDash::new(vec![4.0 * px, 3.0 * px], 0.0), ..Default::default() }, Transform::identity(), None); }
        let rot = handle_px(bb, &xf, Handle::Rotate, 26.0 * px as f64);
        let top = handle_px(bb, &xf, Handle::Scale(0, -1), 0.0);
        let mut stem = PathBuilder::new(); stem.move_to(top.0 as f32, top.1 as f32); stem.line_to(rot.0 as f32, rot.1 as f32);
        if let Some(st) = stem.finish() { pm.stroke_path(&st, &blue, &Stroke { width: 1.0 * px, ..Default::default() }, Transform::identity(), None); }
        for hd in HANDLES {
            let q = handle_px(bb, &xf, hd, 26.0 * px as f64); let (qx, qy) = (q.0 as f32, q.1 as f32);
            let mut pb = PathBuilder::new();
            if hd == Handle::Rotate { pb.push_circle(qx, qy, 5.0 * px); } else { let r = 4.0 * px; pb.push_rect(tiny_skia::Rect::from_xywh(qx - r, qy - r, 2.0 * r, 2.0 * r).unwrap()); }
            if let Some(path) = pb.finish() {
                pm.fill_path(&path, &white, FillRule::Winding, Transform::identity(), None);
                pm.stroke_path(&path, &blue, &Stroke { width: 1.5 * px, ..Default::default() }, Transform::identity(), None);
            }
        }
    }
    // the selection box being dragged
    if let Some(b) = ov.band {
        let (a, c) = (to((b.0, b.3)), to((b.2, b.1)));
        let mut rb = PathBuilder::new(); rb.move_to(a.0, a.1); rb.line_to(c.0, a.1); rb.line_to(c.0, c.1); rb.line_to(a.0, c.1); rb.close();
        if let Some(r) = rb.finish() {
            let mut f = Paint::default(); f.set_color_rgba8(ac.0, ac.1, ac.2, 24); pm.fill_path(&r, &f, FillRule::Winding, Transform::identity(), None);
            let mut o = Paint::default(); o.set_color_rgba8(ac.0, ac.1, ac.2, 255); o.anti_alias = true;
            pm.stroke_path(&r, &o, &Stroke { width: 1.0 * px, dash: StrokeDash::new(vec![4.0 * px, 3.0 * px], 0.0), ..Default::default() }, Transform::identity(), None);
        }
    }
    // snapping guides
    if !ov.guides.is_empty() {
        let mut gp = Paint::default(); gp.set_color_rgba8(0xd9, 0x1e, 0x8c, 255); gp.anti_alias = true;
        let mut pb = PathBuilder::new();
        for (vertical, pos) in &ov.guides {
            if *vertical { let x = to((*pos, 0.0)).0; pb.move_to(x, 0.0); pb.line_to(x, h as f32); } else { let y = to((0.0, *pos)).1; pb.move_to(0.0, y); pb.line_to(w as f32, y); }
        }
        if let Some(path) = pb.finish() { pm.stroke_path(&path, &gp, &Stroke { width: 1.0 * px, ..Default::default() }, Transform::identity(), None); }
    }
    // an engraved image: its burn bitmap, placed and scaled on the canvas
    if let Some((bm, r)) = &scene.bitmap {
        let (tl, br) = (to((r.0, r.3)), to((r.2, r.1)));
        let (sx, sy) = ((br.0 - tl.0) / bm.width() as f32, (br.1 - tl.1) / bm.height() as f32);
        let mut frame = PathBuilder::new(); frame.move_to(tl.0, tl.1); frame.line_to(br.0, tl.1); frame.line_to(br.0, br.1); frame.line_to(tl.0, br.1); frame.close();
        let mut white = Paint::default(); white.set_color_rgba8(0xff, 0xff, 0xff, 255);
        let mut edge = Paint::default(); edge.set_color_rgba8(0xc8, 0xc8, 0xc8, 255); edge.anti_alias = true;
        if let Some(f) = frame.finish() {
            pm.fill_path(&f, &white, FillRule::Winding, Transform::identity(), None);
            pm.draw_pixmap(0, 0, bm.as_ref().as_ref(), &PixmapPaint { quality: FilterQuality::Bilinear, ..Default::default() }, Transform::from_row(sx, 0.0, 0.0, sy, tl.0, tl.1), None);
            pm.stroke_path(&f, &edge, &Stroke { width: 1.0 * px, ..Default::default() }, Transform::identity(), None);
        }
    }
    let seg_path = |segs: &[Seg]| { let mut pb = PathBuilder::new(); for (a, b) in segs { let (p, q) = (to(*a), to(*b)); pb.move_to(p.0, p.1); pb.line_to(q.0, q.1); } pb.finish() };
    // rapid moves: thin dashed grey
    if rapids {
        if let Some(path) = seg_path(&scene.rapids) {
            let mut rp = Paint::default(); rp.set_color_rgba8(0x99, 0x99, 0x99, 255); rp.anti_alias = true;
            let stroke = Stroke { width: 1.0 * px, dash: StrokeDash::new(vec![4.0 * px, 4.0 * px], 0.0), ..Default::default() };
            pm.stroke_path(&path, &rp, &stroke, Transform::identity(), None);
        }
    }
    // the tool path: first the footprint of the tool (one translucent band as wide as the tool), then the centre line
    let all = scene.cuts.len() + scene.tabs.len();
    let width = if all > 20_000 { 1.0 } else { 1.5 * px };
    let mut blue = Paint::default(); if scene.laser { if dark { blue.set_color_rgba8(0xfb, 0x92, 0x3c, 255) } else { blue.set_color_rgba8(0xc2, 0x41, 0x0c, 255) }; } else { blue.set_color_rgba8(ac.0, ac.1, ac.2, 255); } blue.anti_alias = true;
    if let Some(path) = seg_path(&scene.cuts) {
        if all <= SWATH_MAX && scene.tool_d > 0.0 {
            let mut swath = Paint::default(); swath.set_color_rgba8(ac.0, ac.1, ac.2, 46); swath.anti_alias = true;
            pm.stroke_path(&path, &swath, &Stroke { width: (scene.tool_d * base) as f32, line_cap: LineCap::Round, line_join: LineJoin::Round, ..Default::default() }, Transform::identity(), None);
        }
        pm.stroke_path(&path, &blue, &Stroke { width, ..Default::default() }, Transform::identity(), None);
    }
    // holding tabs: the tool rides high here, so show them in amber
    if let Some(path) = seg_path(&scene.tabs) {
        let mut amber = Paint::default(); amber.set_color_rgba8(0xd9, 0x77, 0x06, 255); amber.anti_alias = true;
        pm.stroke_path(&path, &amber, &Stroke { width: 3.0 * px, line_cap: LineCap::Butt, ..Default::default() }, Transform::identity(), None);
    }
    // travel direction: a small arrow every 25 mm of path on the profile modes
    if scene.mode <= 2 && all <= SWATH_MAX {
        let mut ab = PathBuilder::new();
        let (mut run, spacing) = (0.0f64, 25.0f64);
        for (a, b) in scene.cuts.iter().chain(scene.tabs.iter()) {
            let len = (b.0 - a.0).hypot(b.1 - a.1);
            if len == 0.0 { continue; }
            let (ux, uy) = ((b.0 - a.0) / len, (b.1 - a.1) / len);
            let mut at = spacing - run % spacing; if run == 0.0 { at = spacing / 2.0; }
            while at < len {
                let c = to((a.0 + ux * at, a.1 + uy * at));
                let (dx, dy) = (ux as f32, -uy as f32); // screen Y is flipped
                let s = 5.0 * px;
                ab.move_to(c.0 + dx * s, c.1 + dy * s);
                ab.line_to(c.0 - dx * s - dy * s * 0.7, c.1 - dy * s + dx * s * 0.7);
                ab.line_to(c.0 - dx * s + dy * s * 0.7, c.1 - dy * s - dx * s * 0.7);
                ab.close();
                at += spacing;
            }
            run += len;
        }
        if let Some(path) = ab.finish() { pm.fill_path(&path, &blue, FillRule::Winding, Transform::identity(), None); }
    }
    pm
}

// ---------------------------------------------------------------------------------------------------------------

fn arg_value(prefix: &str) -> Option<String> { std::env::args().find_map(|a| a.strip_prefix(prefix).map(|v| v.to_string())) }

fn main() {
    let arg = std::env::args().nth(1);
    let headless = arg.as_deref() == Some("--screenshot") || arg.as_deref().map_or(false, |a| a.ends_with(".png"));
    let out = std::env::args().nth(2).filter(|a| a.ends_with(".png")).or(arg.clone().filter(|a| a.ends_with(".png"))).unwrap_or_else(|| "spike.png".into());
    let window = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
    if headless {
        slint::platform::set_platform(Box::new(Headless { window: window.clone() })).unwrap();
        window.set_size(PhysicalSize::new(1280, 800));
    }
    let app = App::new().unwrap();
    // appearance: 0 follow the system, 1 light, 2 dark; remembered in the home folder
    let theme_path = std::env::var_os("HOME").map(|h| std::path::PathBuf::from(h).join(".rustmaker-theme"));
    { use slint::Global; let saved = theme_path.as_ref().and_then(|p| std::fs::read_to_string(p).ok()).and_then(|t| t.trim().parse::<i32>().ok()).filter(|m| (0..=2).contains(m)).unwrap_or(0);
      Signal::get(&app).set_mode(if std::env::args().any(|a| a == "--dark") { 2 } else { saved }); }
    { let tp = theme_path.clone(); app.on_theme_set(move |m| { if let Some(p) = &tp { let _ = std::fs::write(p, m.to_string()); } }); }

    // the document: an SVG given on the command line (--svg=PATH), otherwise the built-in star
    let doc = match arg_value("--svg=") { Some(p) => read_svg_file(std::path::Path::new(&p)).unwrap_or_else(|e| { eprintln!("{e}"); star_doc() }), None => star_doc() };
    app.set_file_name(doc.name.clone().into());
    // headless screenshots of every mode and option
    if let Some(m) = arg_value("--mode=").and_then(|v| v.parse::<i32>().ok()) { app.set_mode(m); }
    if let Some(m) = arg_value("--panel=").and_then(|v| v.parse::<i32>().ok()) { app.set_panel(m); }
    if let Some(d) = arg_value("--dir=").and_then(|v| v.parse::<i32>().ok()) { app.set_dir(d); }
    if let Some(n) = arg_value("--tabs=") { app.set_tab_count(n.into()); }
    if std::env::args().any(|a| a == "--rapids") { app.set_show_rapids(true); }
    // --select=0,1 and --op=N: headless check of the form builder
    let mut doc = doc; let mut ed = Editor::new();
    if let Some(v) = arg_value("--select=") { ed.sel = v.split(',').filter_map(|x| x.parse().ok()).collect(); }
    if let Some(l) = arg_value("--layer=").and_then(|v| v.parse::<u8>().ok()) { set_layer_selected(&mut doc, &mut ed, l); }
    push_layers(&app, &doc); show_layer(&app, &doc, &ed);
    let mut msg = String::new();
    if let Some(o) = arg_value("--op=").and_then(|v| v.parse::<usize>().ok()) { msg = run_op(&mut doc, &mut ed, o).unwrap_or_else(|e| e); }
    if let Some(p) = arg_value("--save=") { println!("{}", save_svg_file(&doc, std::path::Path::new(&p)).map_or_else(|e| e, |_| format!("gespeichert: {p}"))); }
    show_edit(&app, &ed, &msg);
    let sel0 = selection_rings(&doc, &ed.sel);
    let ov0 = Overlay { handles: sel_bbox(&doc.shapes, &ed.sel), guides: vec![], band: None, dark: std::env::args().any(|a| a == "--dark") };
    // laser: --machine=1 [--image=PATH] [--lmode=0|1] [--gcode=PATH]
    if arg_value("--machine=").as_deref() == Some("1") { app.set_machine(1); }
    let image_arg = arg_value("--image=").map(|p| load_image(std::path::Path::new(&p)).unwrap_or_else(|e| { eprintln!("{e}"); std::process::exit(2) }));
    if let Some((n, _)) = &image_arg { app.set_img_name(n.clone().into()); app.set_l_mode(laser::IMAGE); }
    if let Some(m) = arg_value("--lmode=").and_then(|v| v.parse::<i32>().ok()) { app.set_l_mode(m); }
    if let Some(m) = arg_value("--limgmode=").and_then(|v| v.parse::<i32>().ok()) { app.set_l_img_mode(m); }
    let t = Instant::now();
    let (scene, est) = if app.get_machine() == 1 {
        let (s, pl, p) = compute_laser(&doc, image_arg.as_ref(), &read_lform(&app)).unwrap_or_else(|e| { eprintln!("{e}"); std::process::exit(2) });
        if let Some(m) = laser::too_big(&pl) { app.set_l_note(m.clone().into()); eprintln!("{m}"); if arg_value("--gcode=").is_some() { std::process::exit(3); } }
        if let Some(path) = arg_value("--gcode=") { std::fs::write(&path, laser::gcode(&pl, &p, "Generated by Rustmaker")).unwrap(); println!("G-Code: {path}"); }
        if s.bitmap.is_some() { app.set_seg_unit("Zeilen".into()); }
        (s, pl.seconds)
    } else { compute(&doc, &read_form(&app)).unwrap() };
    let toolpath_ms = t.elapsed().as_secs_f64() * 1000.0;
    show(&app, &scene, est);
    set_rows(&app, &doc, &ed, &RefCell::new(vec![]));

    let (cw, ch) = (888u32, 696u32);
    let t = Instant::now();
    // --photo=PATH [--quad=x,y,x,y,x,y,x,y (photo pixels; default: the whole photo)] [--bkw=MM --bkh=MM] [--calib]: the photo backdrop
    let bk = arg_value("--photo=").and_then(|p| load_image(std::path::Path::new(&p)).ok()).map(|(_, im)| {
        let mut b = make_backdrop(&im);
        let (pw, ph) = (b.photo.width() as f64, b.photo.height() as f64);
        let q: Vec<f64> = arg_value("--quad=").map(|v| v.split(',').filter_map(|x| x.parse().ok()).collect()).unwrap_or_default();
        b.pts = if q.len() == 8 { q.chunks(2).map(|c| (c[0], c[1])).collect() } else { vec![(0.0, 0.0), (pw, 0.0), (pw, ph), (0.0, ph)] };
        if !std::env::args().any(|a| a == "--calib") {
            let g = |k: &str, d: f64| arg_value(k).and_then(|v| v.parse().ok()).unwrap_or(d);
            if let Err(e) = place_backdrop(&mut b, g("--bkw=", 320.0), g("--bkh=", 350.0)) { eprintln!("{e}"); }
        }
        b
    });
    let bv = bk.as_ref().and_then(|b| back_view(b, doc.size, (0.0, 0.0)));
    let pm = draw(&scene, &sel0, &ov0, cw, ch, 1.0, (0.0, 0.0), 1.0, app.get_show_rapids(), bv.as_ref());
    let draw_ms = t.elapsed().as_secs_f64() * 1000.0;
    let mut buf = SharedPixelBuffer::<Rgba8Pixel>::new(cw, ch);
    buf.make_mut_bytes().copy_from_slice(pm.data());
    app.set_preview(slint::Image::from_rgba8_premultiplied(buf));

    if !headless { return interactive(app, doc, scene, None); }
    if std::env::args().any(|a| a == "--simulate") { return interactive(app, doc, scene, Some(window)); }
    if std::env::args().any(|a| a == "--bad") { app.set_tool("abc".into()); }
    if app.get_machine() == 1 { refresh_laser(&app, &LLast::new(Default::default())); } else { refresh(&app, &Last::new(Default::default())); }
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
    let mut mid = Scene::empty((120.0, 80.0)); mid.cuts = big.iter().take(3_000).cloned().collect();
    let t = Instant::now(); let _ = draw(&mid, &[], &Overlay::default(), cw, ch, 1.0, (0.0, 0.0), 1.0, false, None); let mid_ms = t.elapsed().as_secs_f64() * 1000.0;
    let mut bigs = Scene::empty((120.0, 80.0)); bigs.cuts = big;
    let t = Instant::now(); let _ = draw(&bigs, &[], &Overlay::default(), cw, ch, 1.0, (0.0, 0.0), 1.0, false, None); let big_ms = t.elapsed().as_secs_f64() * 1000.0;
    println!("toolpath {toolpath_ms:.1} ms, {} segments; draw {draw_ms:.1} ms; ui render {ui_ms:.1} ms; 3k segments with tool footprint {mid_ms:.1} ms; 200k segments {big_ms:.1} ms", scene.cuts.len() + scene.tabs.len());
}

/// The native save dialog (macOS and Windows; the dialog asks before overwriting).
#[cfg(any(target_os = "macos", target_os = "windows"))]
fn save_dialog(name: &str) -> Option<std::path::PathBuf> { rfd::FileDialog::new().add_filter("SVG", &["svg"]).set_file_name(name).save_file() }
#[cfg(any(target_os = "macos", target_os = "windows"))]
fn save_gcode_dialog(name: &str) -> Option<std::path::PathBuf> { rfd::FileDialog::new().add_filter("G-Code", &["nc", "gcode"]).set_file_name(name).save_file() }
#[cfg(any(target_os = "macos", target_os = "windows"))]
fn pick_image() -> Option<std::path::PathBuf> { rfd::FileDialog::new().add_filter("Bild", &["png", "jpg", "jpeg"]).pick_file() }
#[cfg(not(any(target_os = "macos", target_os = "windows")))]
fn save_gcode_dialog(_name: &str) -> Option<std::path::PathBuf> { eprintln!("Kein Speichern-Dialog auf diesem System: --gcode=PFAD benutzen"); None }
#[cfg(not(any(target_os = "macos", target_os = "windows")))]
fn pick_image() -> Option<std::path::PathBuf> { eprintln!("Kein Öffnen-Dialog auf diesem System: --image=PFAD benutzen"); None }
#[cfg(not(any(target_os = "macos", target_os = "windows")))]
fn save_dialog(_name: &str) -> Option<std::path::PathBuf> { eprintln!("Kein Speichern-Dialog auf diesem System: --save=PFAD benutzen"); None }

/// The native open dialog (macOS and Windows; other systems use `--svg=PATH`).
#[cfg(any(target_os = "macos", target_os = "windows"))]
fn pick_svg() -> Option<std::path::PathBuf> { rfd::FileDialog::new().add_filter("SVG", &["svg"]).pick_file() }
#[cfg(not(any(target_os = "macos", target_os = "windows")))]
fn pick_svg() -> Option<std::path::PathBuf> { eprintln!("Kein Öffnen-Dialog auf diesem System: --svg=PFAD benutzen"); None }

/// A photo under the design: first shown as it is for marking four corners, then flattened to millimetres.
struct Backdrop { photo: Rc<image::RgbaImage>, thumb: Rc<tiny_skia::Pixmap>, calib: bool, pts: Vec<Pt>, placed: Option<(Rc<tiny_skia::Pixmap>, Pt)>, show: bool }
/// What the canvas draws of it: the picture, the mm rectangle it covers, its opacity and the corners marked so far (mm).
struct BackView { pm: Rc<tiny_skia::Pixmap>, rect: BBox, alpha: f32, dots: Vec<Pt> }

/// Where the unflattened photo is shown while marking corners: fitted into the document (at least 200 mm), centred.
fn calib_rect(photo: (u32, u32), doc: Pt) -> BBox {
    let (bw, bh) = (doc.0.max(200.0), doc.1.max(200.0));
    let k = (bw / photo.0 as f64).min(bh / photo.1 as f64);
    let (w, h) = (photo.0 as f64 * k, photo.1 as f64 * k);
    (-w / 2.0, -h / 2.0, w / 2.0, h / 2.0)
}
fn mm_to_photo(r: BBox, photo: (u32, u32), p: Pt) -> Pt { ((p.0 - r.0) / (r.2 - r.0) * photo.0 as f64, (r.3 - p.1) / (r.3 - r.1) * photo.1 as f64) }
fn photo_to_mm(r: BBox, photo: (u32, u32), q: Pt) -> Pt { (r.0 + q.0 / photo.0 as f64 * (r.2 - r.0), r.3 - q.1 / photo.1 as f64 * (r.3 - r.1)) }

fn back_view(b: &Backdrop, doc: Pt, off: Pt) -> Option<BackView> {
    let ps = (b.photo.width(), b.photo.height());
    if b.calib {
        let r = calib_rect(ps, doc);
        return Some(BackView { pm: b.thumb.clone(), rect: r, alpha: 1.0, dots: b.pts.iter().map(|&q| photo_to_mm(r, ps, q)).collect() });
    }
    let (pm, (w, h)) = b.placed.as_ref()?;
    if !b.show { return None; }
    Some(BackView { pm: pm.clone(), rect: (off.0 - w / 2.0, off.1 - h / 2.0, off.0 + w / 2.0, off.1 + h / 2.0), alpha: 0.6, dots: vec![] })
}

fn make_backdrop(img: &image::DynamicImage) -> Backdrop {
    let photo = img.to_rgba8();
    let k = (1600.0 / photo.width().max(photo.height()) as f64).min(1.0);
    let small = if k < 1.0 { image::imageops::resize(&photo, (photo.width() as f64 * k).round().max(1.0) as u32, (photo.height() as f64 * k).round().max(1.0) as u32, image::imageops::FilterType::Triangle) } else { photo.clone() };
    let mut pm = tiny_skia::Pixmap::new(small.width(), small.height()).unwrap();
    pm.data_mut().copy_from_slice(small.as_raw()); // opaque photo: premultiplied equals straight
    Backdrop { photo: Rc::new(photo), thumb: Rc::new(pm), calib: true, pts: vec![], placed: None, show: true }
}

/// Flatten the photo along the four marked corners (`w` x `h` mm) into a picture for the canvas.
fn place_backdrop(b: &mut Backdrop, w: f64, h: f64) -> Result<(), String> {
    if b.pts.len() != 4 { return Err("Erst vier Ecken anklicken".into()); }
    let quad = [b.pts[0], b.pts[1], b.pts[2], b.pts[3]];
    if !backdrop::is_proper_quad(&quad) { return Err("Die Ecken kreuzen sich oder liegen auf einer Linie: neu markieren (oben links, oben rechts, unten rechts, unten links)".into()); }
    let ppm = (2400.0 / w.max(h)).min(4.0);
    let (data, nw, nh) = backdrop::flatten(&b.photo, quad, w, h, ppm).ok_or("Entzerren nicht möglich")?;
    let mut pm = tiny_skia::Pixmap::new(nw, nh).ok_or("Bild zu groß")?;
    pm.data_mut().copy_from_slice(&data);
    b.placed = Some((Rc::new(pm), (w, h))); b.calib = false;
    Ok(())
}

struct View { zoom: f64, pan: Pt, size: (u32, u32), scale: f64 }

/// Windowed mode (macOS/Windows/Linux desktop): scroll to zoom around the pointer, drag to pan, menu bar, focus ring on the button.
fn interactive(app: App, doc: Doc, scene: Scene, sim: Option<Rc<MinimalSoftwareWindow>>) {
    let view = Rc::new(RefCell::new(View { zoom: 1.0, pan: (0.0, 0.0), size: (888, 696), scale: app.window().scale_factor() as f64 }));
    let scene = Rc::new(RefCell::new(scene));
    let doc = Rc::new(RefCell::new(doc));
    let ed = Rc::new(RefCell::new(Editor::new()));
    let guides: Rc<RefCell<Vec<(bool, f64)>>> = Rc::new(RefCell::new(vec![]));
    let img: Rc<RefCell<Option<(String, image::DynamicImage)>>> = Rc::new(RefCell::new(None));
    let plan: Rc<RefCell<Option<(laser::LaserPlan, laser::LParams)>>> = Rc::new(RefCell::new(None));
    let cplan: Rc<RefCell<Option<(Value, CncPathSettings)>>> = Rc::new(RefCell::new(None));
    let llast: Rc<LLast> = Rc::new(RefCell::new(Default::default()));
    let drag = Rc::new(RefCell::new(Drag::Idle));
    let weak = app.as_weak();
    let back: Rc<RefCell<Option<Backdrop>>> = Rc::new(RefCell::new(None));
    let gscene: Rc<RefCell<Option<Scene>>> = Rc::new(RefCell::new(None));
    let rows_cache: Rc<RefCell<Vec<(String, String, bool, i32)>>> = Rc::new(RefCell::new(vec![]));
    let redraw = {
        let (view, scene, weak, doc, ed, guides, back, gscene, drag, rows_cache) = (view.clone(), scene.clone(), weak.clone(), doc.clone(), ed.clone(), guides.clone(), back.clone(), gscene.clone(), drag.clone(), rows_cache.clone());
        Rc::new(move || {
            let v = view.borrow(); let t = Instant::now();
            let Some(app) = weak.upgrade() else { return };
            set_rows(&app, &doc.borrow(), &ed.borrow(), &rows_cache);
            let gv = gscene.borrow().is_some();
            let sel = if gv { vec![] } else { selection_rings(&doc.borrow(), &ed.borrow().sel) };
            let mut ov = if gv { Overlay::default() } else { Overlay { handles: sel_bbox(&doc.borrow().shapes, &ed.borrow().sel), guides: guides.borrow().clone(), dark: false, band: match &*drag.borrow() { Drag::Band { start, cur, .. } => Some((start.0.min(cur.0), start.1.min(cur.1), start.0.max(cur.0), start.1.max(cur.1))), _ => None } } };
            ov.dark = app.get_dark();
            let off = (app.get_bk_x().trim().replace(',', ".").parse::<f64>().unwrap_or(0.0), app.get_bk_y().trim().replace(',', ".").parse::<f64>().unwrap_or(0.0));
            let bv = back.borrow().as_ref().and_then(|b| back_view(b, doc.borrow().size, off));
            let gs = gscene.borrow(); let sc = scene.borrow(); let pm = draw(gs.as_ref().unwrap_or(&sc), &sel, &ov, v.size.0.max(1), v.size.1.max(1), v.zoom, v.pan, v.scale as f32, app.get_show_rapids(), bv.as_ref());
            let mut buf = SharedPixelBuffer::<Rgba8Pixel>::new(pm.width(), pm.height());
            buf.make_mut_bytes().copy_from_slice(pm.data());
            app.set_preview(slint::Image::from_rgba8_premultiplied(buf)); app.set_draw_time(format!("{:.1} ms", t.elapsed().as_secs_f64() * 1000.0).into());
        })
    };
    { let (view, redraw) = (view.clone(), redraw.clone());
      app.on_canvas_size(move |w, h| { { let mut v = view.borrow_mut(); let sc = v.scale; v.size = ((w as f64 * sc).round() as u32, (h as f64 * sc).round() as u32); } redraw(); }); }
    { let (view, redraw) = (view.clone(), redraw.clone());
      app.on_canvas_scroll(move |dy, x, y| { {
          let mut v = view.borrow_mut();
          if dy == 0.0 && x == 0.0 && y == 0.0 { v.zoom = 1.0; v.pan = (0.0, 0.0); } else {
              let f = (1.0f64 + 0.0015).powf(dy as f64); let nz = (v.zoom * f).clamp(0.2, 60.0); let k = nz / v.zoom;
              let (cx, cy) = (v.size.0 as f64 / 2.0, v.size.1 as f64 / 2.0); let (x, y) = (x as f64 * v.scale, y as f64 * v.scale);
              v.pan.0 = (x - cx) - ((x - cx) - v.pan.0) * k; v.pan.1 = (y - cy) - ((y - cy) - v.pan.1) * k; v.zoom = nz; } } redraw(); }); }
    { let redraw = redraw.clone(); app.on_view_changed(move || redraw()); }
    { let (doc, weak) = (doc.clone(), weak.clone());
      app.on_menu_save(move || {
          let Some(app) = weak.upgrade() else { return };
          let stem = std::path::Path::new(&doc.borrow().name).file_stem().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "formen".into());
          let Some(path) = save_dialog(&format!("{stem}-bearbeitet.svg")) else { return };
          let msg = match save_svg_file(&doc.borrow(), &path) { Ok(()) => format!("Gespeichert: {}", path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()), Err(e) => e };
          app.set_sel_text(msg.into());
      }); }
    { let w = weak.clone(); app.on_menu_quit(move || { if let Some(a) = w.upgrade() { let _ = a.hide(); } }); }

    let last: Rc<Last> = Rc::new(RefCell::new(Default::default()));
    { let f = read_form(&app); *last.borrow_mut() = f.v; }
    { let f = read_lform(&app); *llast.borrow_mut() = f.v; }
    // a changed laser field makes the shown preview (and the G-code that would be saved from it) stale: compute again first
    { let (w, last, llast, plan, cplan) = (weak.clone(), last.clone(), llast.clone(), plan.clone(), cplan.clone());
      app.on_fields_changed(move || { if let Some(a) = w.upgrade() {
          if a.get_machine() == 1 {
              refresh_laser(&a, &llast);
              if plan.borrow_mut().take().is_some() { a.set_gcode_ready(false); a.set_l_note("Werte geändert: erst „Vorschau berechnen“, dann speichern.".into()); }
          } else {
              refresh(&a, &last);
              if cplan.borrow_mut().take().is_some() { a.set_gcode_ready(false); a.set_l_note("Werte geändert: erst „Werkzeugweg berechnen“, dann speichern.".into()); }
          } } }); }
    { let (w, llast) = (weak.clone(), llast.clone()); app.on_laser_reset(move |i| { if let Some(a) = w.upgrade() { reset_lfield(&a, &llast, i as usize); } }); }
    { let (w, last) = (weak.clone(), last.clone()); app.on_reset_field(move |i| { if let Some(a) = w.upgrade() { reset_field(&a, &last, i as usize); } }); }

    // compute from the current form and show the result; on failure keep the design but drop the tool path
    let generate = {
        let (scene, doc, redraw, weak, img, plan, cplan, llast) = (scene.clone(), doc.clone(), redraw.clone(), weak.clone(), img.clone(), plan.clone(), cplan.clone(), llast.clone());
        Rc::new(move || {
            let Some(app) = weak.upgrade() else { return };
            if push_layers(&app, &doc.borrow()) && app.get_machine() == 1 { refresh_laser(&app, &llast); }
            if !app.get_valid() { return; }
            let result = if app.get_machine() == 1 {
                compute_laser(&doc.borrow(), img.borrow().as_ref(), &read_lform(&app)).map(|(s, pl, p)| { let est = pl.seconds; let rows = pl.rows; *plan.borrow_mut() = Some((pl, p)); (s, est, Some(rows)) })
            } else { *plan.borrow_mut() = None; compute_full(&doc.borrow(), &read_form(&app)).map(|(s, e, tp, st)| { *cplan.borrow_mut() = Some((tp, st)); (s, e, None) }) };
            if app.get_machine() == 1 { *cplan.borrow_mut() = None; }
            if result.is_err() { *cplan.borrow_mut() = None; }
            app.set_gcode_ready(plan.borrow().is_some() || cplan.borrow().is_some());
            app.set_cnc_hint(cplan.borrow().as_ref().map(|(_, st)| cncjob::summary(st)).unwrap_or_default().into());
            if let Some((tp, _)) = cplan.borrow().as_ref() { match cncjob::too_big(tp) { Some(m) => { app.set_l_note(m.into()); app.set_gcode_ready(false); } None => app.set_l_note("".into()) } }
            match result {
                Ok((new, est, rows)) => {
                    app.set_error("".into()); show(&app, &new, est);
                    if let Some((pl, _)) = plan.borrow().as_ref() { match laser::too_big(pl) { Some(m) => { app.set_l_note(m.into()); app.set_gcode_ready(false); } None => app.set_l_note("".into()) } }
                    if let Some(r) = rows { if new.bitmap.is_some() { app.set_segments(format!("{r}").into()); app.set_seg_unit("Zeilen".into()); } else { app.set_seg_unit("Linien".into()); } }
                    *scene.borrow_mut() = new;
                }
                Err(e) => {
                    *plan.borrow_mut() = None; app.set_gcode_ready(false);
                    app.set_estimate("–".into()); app.set_segments("0".into()); app.set_error(e.into());
                    let d = doc.borrow(); let mut s = Scene::empty(d.size); if !(app.get_machine() == 1 && app.get_l_mode() == laser::IMAGE) { s.design = d.design.clone(); s.layers = d.layers.clone(); s.colours = app.get_machine() == 1; } *scene.borrow_mut() = s;
                }
            }
            redraw();
        })
    };
    { let generate = generate.clone(); app.on_generate(move || generate()); }
    // form builder: after every edit the old toolpath is stale, so recompute it (or show the bare design if the form is invalid)
    let after_edit = {
        let (doc, scene, generate, redraw, weak, llast, ed, plan, cplan) = (doc.clone(), scene.clone(), generate.clone(), redraw.clone(), weak.clone(), llast.clone(), ed.clone(), plan.clone(), cplan.clone());
        Rc::new(move || {
            let Some(app) = weak.upgrade() else { return };
            show_layer(&app, &doc.borrow(), &ed.borrow());
            if push_layers(&app, &doc.borrow()) && app.get_machine() == 1 { refresh_laser(&app, &llast); }
            if app.get_valid() { generate(); } else {
                // the shapes changed under a form that is not valid: the old plan no longer fits them
                *plan.borrow_mut() = None; *cplan.borrow_mut() = None; app.set_gcode_ready(false);
                let d = doc.borrow(); let mut s = Scene::empty(d.size); s.design = d.design.clone(); s.layers = d.layers.clone(); s.colours = app.get_machine() == 1; *scene.borrow_mut() = s; redraw();
            }
        })
    };
    // pointer: click selects, dragging a shape moves it, dragging a handle scales or rotates, dragging empty space pans
    let xf_of = |v: &View, d: &Doc| Xf { w: v.size.0.max(1) as f64, h: v.size.1.max(1) as f64, base: fit(d.size, v.size.0.max(1), v.size.1.max(1)) * v.zoom, pan: v.pan };
    { let (doc, ed, view, drag, weak, back, redraw) = (doc.clone(), ed.clone(), view.clone(), drag.clone(), weak.clone(), back.clone(), redraw.clone());
      app.on_canvas_down(move |x, y, additive| {
          let Some(app) = weak.upgrade() else { return };
          if app.get_gview_open() { *drag.borrow_mut() = Drag::Idle; return; }
          let v = view.borrow(); let d = doc.borrow(); let e = ed.borrow();
          let p = (x as f64 * v.scale, y as f64 * v.scale);
          let xf = xf_of(&v, &d); let mm = xf.mm(p);
          // marking the corners of the photo: the click is a corner, not a selection
          { let mut bk = back.borrow_mut();
            if let Some(b) = bk.as_mut().filter(|b| b.calib) {
                let ps = (b.photo.width(), b.photo.height());
                let q = mm_to_photo(calib_rect(ps, d.size), ps, mm);
                if q.0 >= 0.0 && q.1 >= 0.0 && q.0 <= ps.0 as f64 && q.1 <= ps.1 as f64 && b.pts.len() < 4 {
                    b.pts.push(q);
                    app.set_bk_points(b.pts.len() as i32);
                    app.set_bk_text(if b.pts.len() < 4 { ["Ecke 2 von 4: oben rechts anklicken", "Ecke 3 von 4: unten rechts anklicken", "Ecke 4 von 4: unten links anklicken"][b.pts.len() - 1].into() }
                        else { "Vier Ecken markiert. Größe des Rechtecks prüfen, dann „Anwenden“.".into() });
                    drop(bk); drop(v); drop(d); drop(e); redraw();
                }
                return;
            } }
          if let Some(bb) = sel_bbox(&d.shapes, &e.sel) {
              if let Some(h) = hit_handle(bb, &xf, p, 8.0 * v.scale, 26.0 * v.scale) {
                  let kind = match h { Handle::Rotate => Kind::Rotate { about: centre(bb), start: angle_deg(centre(bb), mm) }, _ => Kind::Scale { h, bb } };
                  *drag.borrow_mut() = Drag::Shapes { before: d.shapes.clone(), orig: originals(&d.shapes, &e.sel), kind, changed: false };
                  return;
              }
          }
          *drag.borrow_mut() = Drag::Pending { down: p, down_mm: mm, hit: d.shapes.pick(mm), additive };
      }); }
    { let (doc, ed, view, drag, scene, guides, redraw, weak) = (doc.clone(), ed.clone(), view.clone(), drag.clone(), scene.clone(), guides.clone(), redraw.clone(), weak.clone());
      app.on_canvas_move(move |x, y, pressed| {
          let Some(app) = weak.upgrade() else { return };
          let sc = view.borrow().scale;
          let p = (x as f64 * sc, y as f64 * sc);
          if !pressed {
              let v = view.borrow(); let d = doc.borrow(); let e = ed.borrow();
              let xf = xf_of(&v, &d);
              let c = match sel_bbox(&d.shapes, &e.sel) {
                  Some(bb) => match hit_handle(bb, &xf, p, 8.0 * sc, 26.0 * sc) { Some(h) => cursor_for(Some(h)), None => if d.shapes.pick(xf.mm(p)).map_or(false, |i| e.sel.contains(&i)) { 1 } else { 0 } },
                  None => 0 };
              if app.get_cursor() != c { app.set_cursor(c); }
              return;
          }
          let mut dr = drag.borrow_mut();
          // a press turns into a pan or a move once the pointer has left a 4 px circle
          if let Drag::Pending { down, down_mm, hit, additive } = &*dr {
              if (p.0 - down.0).hypot(p.1 - down.1) <= 4.0 * sc { return; }
              let (down, down_mm, hit, additive) = (*down, *down_mm, *hit, *additive);
              *dr = match hit {
                  Some(i) => {
                      let mut e = ed.borrow_mut(); let d = doc.borrow();
                      if !e.sel.contains(&i) { if additive { e.sel.push(i) } else { e.sel = vec![i] } }
                      show_edit(&app, &e, ""); show_layer(&app, &d, &e);
                      Drag::Shapes { before: d.shapes.clone(), orig: originals(&d.shapes, &e.sel), kind: Kind::Move { start: down_mm }, changed: false }
                  }
                  None if additive => Drag::Band { start: down_mm, cur: down_mm, base: ed.borrow().sel.clone() },
                  None => Drag::Pan { last: down },
              };
          }
          match &mut *dr {
              Drag::Pan { last } => {
                  { let mut v = view.borrow_mut(); v.pan.0 += p.0 - last.0; v.pan.1 += p.1 - last.1; }
                  *last = p; drop(dr); redraw();
              }
              Drag::Band { start, cur, base } => {
                  { let v = view.borrow(); let d = doc.borrow(); *cur = xf_of(&v, &d).mm(p); }
                  let (x0, y0, x1, y1) = (start.0.min(cur.0), start.1.min(cur.1), start.0.max(cur.0), start.1.max(cur.1));
                  let mut sel = base.clone();
                  { let d = doc.borrow();
                    for (i, sh) in d.shapes.shapes.iter().enumerate() { let b = sh.bbox(); if b.0 <= x1 && b.2 >= x0 && b.1 <= y1 && b.3 >= y0 && !sel.contains(&i) { sel.push(i); } }
                    let mut e = ed.borrow_mut(); e.sel = sel; show_edit(&app, &e, ""); show_layer(&app, &d, &e); }
                  drop(dr); redraw();
              }
              Drag::Shapes { orig, kind, changed, .. } => {
                  let v = view.borrow(); let mut d = doc.borrow_mut(); let e = ed.borrow();
                  let xf = xf_of(&v, &d); let cur = xf.mm(p);
                  let bb = union_bbox(orig.iter().map(|(_, s)| s.bbox())).unwrap_or((0.0, 0.0, 0.0, 0.0));
                  let mut g = vec![];
                  let tf = match kind {
                      Kind::Move { start } => {
                          let others: Vec<BBox> = d.shapes.shapes.iter().enumerate().filter(|(i, _)| !e.sel.contains(i)).map(|(_, s)| s.bbox()).collect();
                          let (dx, dy) = (cur.0 - start.0, cur.1 - start.1);
                          if app.get_snap() { let (dx, dy, gg) = snap_move(bb, dx, dy, &others, 6.0 * sc / xf.base); g = gg; Tf::Move(dx, dy) } else { Tf::Move(dx, dy) }
                      }
                      Kind::Scale { h, bb } => scale_for(*bb, *h, cur),
                      Kind::Rotate { about, start } => rotate_for(*about, *start, cur),
                  };
                  for (i, sh) in apply_tf(orig, &tf) {
                      d.shapes.shapes[i] = if matches!(tf, Tf::Rotate(..)) { sh } else { keep_corners(&orig.iter().find(|(j, _)| *j == i).map(|(_, o)| o.clone()).unwrap_or_else(|| sh.clone()), sh) };
                  }
                  d.sync_view();
                  if !*changed { *changed = true; }
                  // the old toolpath no longer fits: show the bare design while dragging
                  let mut s = Scene::empty(d.size); s.design = d.design.clone(); s.layers = d.layers.clone(); s.colours = app.get_machine() == 1; *scene.borrow_mut() = s;
                  *guides.borrow_mut() = g;
                  drop(d); drop(e); drop(v); drop(dr); redraw();
              }
              _ => {}
          }
      }); }
    { let (doc, ed, drag, guides, redraw, after, weak) = (doc.clone(), ed.clone(), drag.clone(), guides.clone(), redraw.clone(), after_edit.clone(), weak.clone());
      app.on_canvas_up(move |_, _| {
          let Some(app) = weak.upgrade() else { return };
          let finished = std::mem::replace(&mut *drag.borrow_mut(), Drag::Idle);
          match finished {
              Drag::Pending { down_mm, additive, .. } => {
                  { let d = doc.borrow(); let mut e = ed.borrow_mut(); click_select(&d.shapes, &mut e.sel, down_mm, additive); show_edit(&app, &e, ""); show_layer(&app, &d, &e); }
                  redraw();
              }
              Drag::Shapes { before, changed, .. } => {
                  guides.borrow_mut().clear();
                  if changed {
                      { let mut d = doc.borrow_mut(); let mut e = ed.borrow_mut(); e.hist.record(before); d.sync(); show_edit(&app, &e, "Geändert"); }
                      after();
                  } else { redraw(); }
              }
              Drag::Band { .. } => redraw(),
              _ => {}
          }
      }); }
    // arrow keys nudge the selection by 1 mm (Shift: 10 mm); Cmd/Ctrl+A selects every shape
    { let (doc, ed, after, weak) = (doc.clone(), ed.clone(), after_edit.clone(), weak.clone());
      app.on_nudge(move |dx, dy| {
          let Some(app) = weak.upgrade() else { return };
          if transform_selected(&mut doc.borrow_mut(), &mut ed.borrow_mut(), Xform::Move(dx as f64, dy as f64)) { show_edit(&app, &ed.borrow(), "Verschoben"); after(); }
      }); }
    { let (doc, ed, redraw, weak) = (doc.clone(), ed.clone(), redraw.clone(), weak.clone());
      app.on_select_all(move || {
          let Some(app) = weak.upgrade() else { return };
          { let d = doc.borrow(); let mut e = ed.borrow_mut(); e.sel = (0..d.shapes.shapes.len()).collect(); show_edit(&app, &e, ""); show_layer(&app, &d, &e); }
          redraw();
      }); }
    { let (doc, ed, after, weak) = (doc.clone(), ed.clone(), after_edit.clone(), weak.clone());
      app.on_duplicate(move || {
          let Some(app) = weak.upgrade() else { return };
          if duplicate_selected(&mut doc.borrow_mut(), &mut ed.borrow_mut()) { show_edit(&app, &ed.borrow(), "Dupliziert"); after(); }
      }); }
    { let (doc, ed, after, weak) = (doc.clone(), ed.clone(), after_edit.clone(), weak.clone());
      app.on_align(move |k| {
          let Some(app) = weak.upgrade() else { return };
          if align_selected(&mut doc.borrow_mut(), &mut ed.borrow_mut(), k) { show_edit(&app, &ed.borrow(), "Ausgerichtet"); after(); }
      }); }
    // a click in the layer list selects that shape (Shift/Ctrl/Cmd adds or removes it)
    { let (doc, ed, redraw, weak) = (doc.clone(), ed.clone(), redraw.clone(), weak.clone());
      app.on_pick_shape(move |i, additive| {
          let Some(app) = weak.upgrade() else { return };
          { let d = doc.borrow(); let mut e = ed.borrow_mut(); let i = i as usize;
            if i < d.shapes.shapes.len() {
                if additive { if let Some(k) = e.sel.iter().position(|&j| j == i) { e.sel.remove(k); } else { e.sel.push(i); } } else { e.sel = vec![i]; }
            }
            show_edit(&app, &e, ""); show_layer(&app, &d, &e); }
          redraw();
      }); }
    { let (doc, ed, after, weak) = (doc.clone(), ed.clone(), after_edit.clone(), weak.clone());
      app.on_set_radius(move || {
          let Some(app) = weak.upgrade() else { return };
          match num(&app.get_sel_r(), "Eckenradius", 0.0, 1000.0, " mm") {
              Ok(r) => { if set_corner_radius(&mut doc.borrow_mut(), &mut ed.borrow_mut(), r) { show_edit(&app, &ed.borrow(), "Eckenradius geändert"); show_layer(&app, &doc.borrow(), &ed.borrow()); after(); } }
              Err(m) => show_edit(&app, &ed.borrow(), &m) }
      }); }
    // Esc: abandon a drag in progress and put the shapes back as they were
    { let (doc, drag, guides, after, w) = (doc.clone(), drag.clone(), guides.clone(), after_edit.clone(), weak.clone());
      app.on_edit_cancel(move || {
          let Some(_) = w.upgrade() else { return };
          let cur = std::mem::replace(&mut *drag.borrow_mut(), Drag::Idle);
          if let Drag::Shapes { before, .. } = cur { { let mut d = doc.borrow_mut(); d.shapes = before; d.sync(); } guides.borrow_mut().clear(); after(); }
      }); }
    { let (doc, ed, after, weak) = (doc.clone(), ed.clone(), after_edit.clone(), weak.clone());
      app.on_edit_op(move |op| {
          let Some(app) = weak.upgrade() else { return };
          let r = run_op(&mut doc.borrow_mut(), &mut ed.borrow_mut(), op as usize);
          match r { Ok(m) => { show_edit(&app, &ed.borrow(), &m); after(); } Err(m) => show_edit(&app, &ed.borrow(), &m) }
      }); }
    { let (doc, ed, after, weak) = (doc.clone(), ed.clone(), after_edit.clone(), weak.clone());
      app.on_edit_delete(move || {
          let Some(app) = weak.upgrade() else { return };
          if delete_selected(&mut doc.borrow_mut(), &mut ed.borrow_mut()) { show_edit(&app, &ed.borrow(), "Gelöscht"); after(); }
      }); }
    { let (doc, ed, after, weak) = (doc.clone(), ed.clone(), after_edit.clone(), weak.clone());
      app.on_set_layer(move |l| {
          let Some(app) = weak.upgrade() else { return };
          if set_layer_selected(&mut doc.borrow_mut(), &mut ed.borrow_mut(), l as u8) { show_edit(&app, &ed.borrow(), &format!("Ebene {}", l + 1)); after(); }
      }); }
    for redo in [false, true] {
        let (doc, ed, after, weak) = (doc.clone(), ed.clone(), after_edit.clone(), weak.clone());
        let f = move || {
            let Some(app) = weak.upgrade() else { return };
            if undo_redo(&mut doc.borrow_mut(), &mut ed.borrow_mut(), redo) { show_edit(&app, &ed.borrow(), if redo { "Wiederholt" } else { "Rückgängig" }); after(); }
        };
        if redo { app.on_edit_redo(f); } else { app.on_edit_undo(f); }
    }
    { let (doc, ed, after, weak) = (doc.clone(), ed.clone(), after_edit.clone(), weak.clone());
      app.on_add_shape(move || {
          let Some(app) = weak.upgrade() else { return };
          let kind = app.get_shape_kind();
          let r = (|| -> Result<(f64, f64, f64, f64, f64), String> {
              let w = num(&app.get_new_w(), if kind == 1 { "Durchmesser" } else { "Breite" }, 0.1, 2000.0, " mm")?;
              let h = if kind == 1 { w } else { num(&app.get_new_h(), "Höhe", 0.1, 2000.0, " mm")? };
              let rad = if kind == 1 { 0.0 } else { num(&app.get_new_r(), "Eckenradius", 0.0, 1000.0, " mm")? };
              Ok((w, h, num(&app.get_new_x(), "Mitte X", -2000.0, 2000.0, " mm")?, num(&app.get_new_y(), "Mitte Y", -2000.0, 2000.0, " mm")?, rad))
          })();
          match r { Ok((w, h, x, y, rad)) => { let m = add_shape(&mut doc.borrow_mut(), &mut ed.borrow_mut(), kind, w, h, x, y, rad); show_edit(&app, &ed.borrow(), &m); after(); }
                    Err(m) => show_edit(&app, &ed.borrow(), &m) }
      }); }
    { let (doc, ed, after, weak) = (doc.clone(), ed.clone(), after_edit.clone(), weak.clone());
      app.on_transform(move |kind| {
          let Some(app) = weak.upgrade() else { return };
          let t = match kind {
              0 => num(&app.get_mv_x(), "Verschieben X", -2000.0, 2000.0, " mm").and_then(|x| num(&app.get_mv_y(), "Verschieben Y", -2000.0, 2000.0, " mm").map(|y| Xform::Move(x, y))),
              1 => num(&app.get_rot(), "Drehen", -360.0, 360.0, "°").map(Xform::Rotate),
              2 => num(&app.get_scl(), "Skalieren", 1.0, 10000.0, " %").map(|p| Xform::Scale(p / 100.0)),
              3 => Ok(Xform::MirrorH), _ => Ok(Xform::MirrorV) };
          match t {
              Ok(t) => { if transform_selected(&mut doc.borrow_mut(), &mut ed.borrow_mut(), t) { show_edit(&app, &ed.borrow(), "Geändert"); after(); } else { show_edit(&app, &ed.borrow(), "Erst eine Form anklicken"); } }
              Err(m) => show_edit(&app, &ed.borrow(), &m) }
      }); }
    // photo underneath: open, mark four corners, flatten, show
    { let (back, redraw, w) = (back.clone(), redraw.clone(), weak.clone());
      app.on_bk_open(move || {
          let Some(a) = w.upgrade() else { return };
          let Some(path) = pick_image() else { return };
          match load_image(&path) {
              Ok((name, im)) => {
                  *back.borrow_mut() = Some(make_backdrop(&im));
                  a.set_bk_name(name.into()); a.set_bk_state(2); a.set_bk_points(0);
                  a.set_bk_text("Ecke 1 von 4: oben links des Referenzrechtecks anklicken (Ecken des Materials oder der Platte)".into());
                  redraw();
              }
              Err(e) => a.set_bk_text(e.into()),
          }
      }); }
    { let (back, redraw, w) = (back.clone(), redraw.clone(), weak.clone());
      app.on_bk_mark(move || {
          let Some(a) = w.upgrade() else { return };
          if let Some(b) = back.borrow_mut().as_mut() { b.calib = true; b.pts.clear(); a.set_bk_state(2); a.set_bk_points(0); a.set_bk_text("Ecke 1 von 4: oben links anklicken".into()); }
          redraw();
      }); }
    { let (back, redraw, w) = (back.clone(), redraw.clone(), weak.clone());
      app.on_bk_apply(move || {
          let Some(a) = w.upgrade() else { return };
          let g = |t: slint::SharedString| t.trim().replace(',', ".").parse::<f64>().ok().filter(|v| *v >= 10.0 && *v <= 2000.0);
          let (Some(wm), Some(hm)) = (g(a.get_bk_w()), g(a.get_bk_h())) else { a.set_bk_text("Breite und Höhe des Rechtecks: Zahl von 10 bis 2000 mm".into()); return };
          if let Some(b) = back.borrow_mut().as_mut() {
              match place_backdrop(b, wm, hm) {
                  Ok(()) => { a.set_bk_state(3); a.set_bk_text("Foto liegt unter den Formen. Die Mitte des Rechtecks ist der Nullpunkt (X/Y verschiebt das Foto).".into()); }
                  Err(e) => a.set_bk_text(e.into()),
              }
          }
          redraw();
      }); }
    { let (back, redraw, w) = (back.clone(), redraw.clone(), weak.clone());
      app.on_bk_clear(move || { if let Some(a) = w.upgrade() { *back.borrow_mut() = None; a.set_bk_state(0); a.set_bk_points(0); a.set_bk_name("".into()); a.set_bk_text("".into()); } redraw(); }); }
    { let (back, redraw) = (back.clone(), redraw.clone());
      app.on_bk_view(move |show| { if let Some(b) = back.borrow_mut().as_mut() { b.show = show; } redraw(); }); }
    { let (generate, w, last, llast) = (generate.clone(), weak.clone(), last.clone(), llast.clone());
      app.on_machine_changed(move || { if let Some(a) = w.upgrade() { if a.get_machine() == 1 { refresh_laser(&a, &llast); } else { refresh(&a, &last); } generate(); } }); }
    { let (img, generate, w, llast) = (img.clone(), generate.clone(), weak.clone(), llast.clone());
      app.on_open_image(move || {
          let Some(a) = w.upgrade() else { return };
          let Some(path) = pick_image() else { return };
          match load_image(&path) {
              Ok(im) => { a.set_img_name(im.0.clone().into()); *img.borrow_mut() = Some(im); a.set_l_mode(laser::IMAGE); refresh_laser(&a, &llast); generate(); }
              Err(e) => a.set_error(e.into()),
          }
      }); }
    // G-code ansehen: parse the text that would be saved and draw what it does, next to the text itself
    {
        let (plan, cplan, doc, gscene, redraw, w) = (plan.clone(), cplan.clone(), doc.clone(), gscene.clone(), redraw.clone(), weak.clone());
        app.on_gview_show(move || {
            let Some(a) = w.upgrade() else { return };
            let (text, kind, depth) = if a.get_machine() == 1 {
                let g = plan.borrow(); let Some((pl, p)) = g.as_ref() else { a.set_l_note("Erst die Vorschau berechnen".into()); return };
                if let Some(m) = laser::too_big(pl) { a.set_l_note(m.into()); return; }
                (laser::gcode(pl, p, "Generated by Rustmaker"), gpreview::Kind::Laser, 0.0)
            } else {
                let g = cplan.borrow(); let Some((tp, st)) = g.as_ref() else { a.set_l_note("Erst den Werkzeugweg berechnen".into()); return };
                if let Some(m) = cncjob::too_big(tp) { a.set_l_note(m.into()); return; }
                (cncjob::gcode(tp, st, "Generated by Rustmaker"), gpreview::Kind::Cnc, st.target_depth)
            };
            let v = gpreview::parse(&text, kind, depth, (320.0, 350.0));
            let mut sc = Scene::empty(doc.borrow().size); sc.design = doc.borrow().design.clone();
            sc.cuts = v.cuts.clone(); sc.rapids = v.travel.clone(); sc.tool_d = 0.0; sc.laser = kind == gpreview::Kind::Laser;
            *gscene.borrow_mut() = Some(sc);
            a.set_gview_stats(gpreview::stats(&v, kind).into());
            a.set_gview_warn(v.warnings.join("\n").into());
            a.set_gview_text(gpreview::excerpt(&text).into());
            a.set_gview_open(true);
            redraw();
        });
    }
    { let (gscene, redraw, w) = (gscene.clone(), redraw.clone(), weak.clone());
      app.on_gview_close(move || { *gscene.borrow_mut() = None; if let Some(a) = w.upgrade() { a.set_gview_open(false); } redraw(); }); }
    { let (plan, cplan, doc, w) = (plan.clone(), cplan.clone(), doc.clone(), weak.clone());
      app.on_save_gcode(move || {
          let Some(a) = w.upgrade() else { return };
          let stem = std::path::Path::new(&doc.borrow().name).file_stem().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "job".into());
          let (text, ext) = if a.get_machine() == 1 {
              let guard = plan.borrow();
              let Some((pl, p)) = guard.as_ref() else { a.set_l_note("Erst die Vorschau berechnen".into()); return };
              if let Some(m) = laser::too_big(pl) { a.set_l_note(m.into()); return; }
              (laser::gcode(pl, p, "Generated by Rustmaker"), "nc")
          } else {
              let guard = cplan.borrow();
              let Some((tp, st)) = guard.as_ref() else { a.set_l_note("Erst den Werkzeugweg berechnen".into()); return };
              if let Some(m) = cncjob::too_big(tp) { a.set_l_note(m.into()); return; }
              (cncjob::gcode(tp, st, "Generated by Rustmaker"), "cnc")
          };
          let Some(path) = save_gcode_dialog(&format!("{stem}.{ext}")) else { return };
          let path = if path.extension().is_none() { path.with_extension(ext) } else { path };
          a.set_l_note(match std::fs::write(&path, text) { Ok(()) => format!("Gespeichert: {}", path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()), Err(e) => format!("Speichern fehlgeschlagen: {e}") }.into());
      }); }
    // Datei > Öffnen: load an SVG, fit the view and compute with the current form values
    { let (doc, view, generate, weak, ed) = (doc.clone(), view.clone(), generate.clone(), weak.clone(), ed.clone());
      app.on_menu_open(move || {
          let Some(app) = weak.upgrade() else { return };
          let Some(path) = pick_svg() else { return };
          match read_svg_file(&path) {
              Ok(new) => { app.set_file_name(new.name.clone().into()); *doc.borrow_mut() = new; *ed.borrow_mut() = Editor::new(); show_edit(&app, &ed.borrow(), ""); { let mut v = view.borrow_mut(); v.zoom = 1.0; v.pan = (0.0, 0.0); } generate(); }
              Err(e) => app.set_error(format!("{}: {e}", path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()).into()),
          }
      }); }
    // machine panel: connect over the network, read the status, put the planned G-code on the machine. Never starts a job.
    {
        #[derive(Default)]
        struct LinkState { host: String, token: Option<String>, info: Option<Value> }
        let link: std::sync::Arc<std::sync::Mutex<LinkState>> = Default::default();
        if let Some(path) = link::config_path() { let (h, t) = link::load(&path); app.set_mk_host(h.into()); link.lock().unwrap().token = t; }
        { let (link, w) = (link.clone(), weak.clone());
          app.on_mk_connect(move || {
              let Some(a) = w.upgrade() else { return };
              let host = a.get_mk_host().trim().to_string();
              if host.is_empty() { a.set_mk_text("Adresse der Maschine eintragen (IP, siehe Touchscreen: Einstellungen › WLAN)".into()); return; }
              a.set_mk_state(1); a.set_mk_busy(true); a.set_mk_text("Verbinde …".into());
              let token = { let mut l = link.lock().unwrap(); l.host = host.clone(); l.token.clone() };
              let (link, w) = (link.clone(), w.clone());
              std::thread::spawn(move || {
                  let say = |t: String, state: i32, busy: bool| { let _ = w.upgrade_in_event_loop(move |a| { a.set_mk_text(t.into()); a.set_mk_state(state); a.set_mk_busy(busy); }); };
                  let mut token = token;
                  for round in 0..20 {
                      match machine_link::connect(&host, token.as_deref()) {
                          Ok(machine_link::Connect::Connected { token: t, info }) => {
                              let (desc, _) = link::describe(&info, link::LASER_10W);
                              let st = machine_link::status(&host, &t).map(|s| link::status_line(&s)).unwrap_or_else(|e| e);
                              if let Some(path) = link::config_path() { let _ = link::save(&path, &host, Some(&t)); }
                              { let mut l = link.lock().unwrap(); l.token = Some(t); l.info = Some(info); }
                              let _ = w.upgrade_in_event_loop(move |a| {
                                  a.set_mk_state(2); a.set_mk_busy(false); a.set_mk_info(desc.into()); a.set_mk_status(st.into());
                                  a.set_mk_text("Verbunden. Übertragen legt die Datei nur ab, gestartet wird am Touchscreen.".into());
                              });
                              return;
                          }
                          Ok(machine_link::Connect::WaitingForTouchscreen { token: t }) => {
                              token = t;
                              say(format!("Verbindung am Touchscreen der Maschine bestätigen … ({}/20)", round + 1), 1, true);
                              std::thread::sleep(std::time::Duration::from_secs(3));
                          }
                          Ok(machine_link::Connect::Refused(m)) => { say(format!("Abgelehnt: {m}"), 0, false); return; }
                          Err(e) => { say(e, 0, false); return; }
                      }
                  }
                  say("Niemand hat am Touchscreen bestätigt".into(), 0, false);
              });
          }); }
        { let (link, w) = (link.clone(), weak.clone());
          app.on_mk_disconnect(move || {
              let Some(a) = w.upgrade() else { return };
              a.set_mk_state(0); a.set_mk_info("".into()); a.set_mk_status("".into()); a.set_mk_text("Getrennt".into());
              let (host, token) = { let mut l = link.lock().unwrap(); l.info = None; (l.host.clone(), l.token.clone()) };
              if let Some(t) = token { std::thread::spawn(move || { let _ = machine_link::disconnect(&host, &t); }); }
          }); }
        { let (link, w) = (link.clone(), weak.clone());
          app.on_mk_refresh(move || {
              let Some(a) = w.upgrade() else { return };
              let (host, token) = { let l = link.lock().unwrap(); (l.host.clone(), l.token.clone().unwrap_or_default()) };
              a.set_mk_busy(true);
              let w = w.clone();
              std::thread::spawn(move || {
                  let r = machine_link::status(&host, &token).map(|s| link::status_line(&s));
                  let _ = w.upgrade_in_event_loop(move |a| { a.set_mk_busy(false); match r { Ok(t) => a.set_mk_status(t.into()), Err(e) => { a.set_mk_state(0); a.set_mk_text(format!("{e} (Verbindung verloren, neu verbinden)").into()); } } });
              });
          }); }
        { let (link, plan, cplan, doc, w) = (link.clone(), plan.clone(), cplan.clone(), doc.clone(), weak.clone());
          app.on_mk_upload(move || {
              let Some(a) = w.upgrade() else { return };
              let (text, ext, want) = if a.get_machine() == 1 {
                  let guard = plan.borrow();
                  let Some((pl, p)) = guard.as_ref() else { a.set_mk_text("Erst im Laser-Reiter die Vorschau berechnen".into()); return };
                  if let Some(m) = laser::too_big(pl) { a.set_mk_text(m.into()); return; }
                  (laser::gcode(pl, p, "Generated by Rustmaker"), "nc", link::LASER_10W)
              } else {
                  let guard = cplan.borrow();
                  let Some((tp, st)) = guard.as_ref() else { a.set_mk_text("Erst im Reiter Werkzeugweg den Werkzeugweg berechnen".into()); return };
                  if let Some(m) = cncjob::too_big(tp) { a.set_mk_text(m.into()); return; }
                  (cncjob::gcode(tp, st, "Generated by Rustmaker"), "cnc", link::CNC_STANDARD)
              };
              let (host, token, info) = { let l = link.lock().unwrap(); (l.host.clone(), l.token.clone().unwrap_or_default(), l.info.clone()) };
              // the machine's own report of what is mounted decides: a laser job must not go to a milling head and the other way round
              if let Some(m) = info.as_ref().and_then(|i| link::describe(i, want).1) { a.set_mk_text(m.into()); return; }
              let name = link::upload_name(&doc.borrow().name, ext);
              a.set_mk_busy(true); a.set_mk_text(format!("Übertrage {name} …").into());
              let w = w.clone();
              std::thread::spawn(move || {
                  let r = machine_link::upload(&host, &token, &name, text.as_bytes());
                  let _ = w.upgrade_in_event_loop(move |a| { a.set_mk_busy(false); a.set_mk_text(match r {
                      Ok(()) => format!("{name} liegt auf der Maschine. Am Touchscreen: Datei wählen, Nullpunkt und Material prüfen, dann starten."),
                      Err(e) => e }.into()); });
              });
          }); }
    }
    if app.get_machine() == 1 { refresh_laser(&app, &llast); } else { refresh(&app, &last); }
    show_edit(&app, &ed.borrow(), "");
    // --auto-link=HOST (test aid, windowed): connect, wait, upload, report on stdout, quit
    let auto_timers = if let Some(host) = arg_value("--auto-link=") {
        app.set_mk_host(host.into());
        let t1 = slint::Timer::default(); let t2 = slint::Timer::default(); let t3 = slint::Timer::default();
        { let w = weak.clone(); t1.start(slint::TimerMode::SingleShot, std::time::Duration::from_millis(500), move || { if let Some(a) = w.upgrade() { a.invoke_mk_connect(); } }); }
        { let w = weak.clone(); t2.start(slint::TimerMode::SingleShot, std::time::Duration::from_millis(8000), move || { if let Some(a) = w.upgrade() { println!("state {} | {} | {} | {}", a.get_mk_state(), a.get_mk_info(), a.get_mk_status(), a.get_mk_text()); a.invoke_generate(); a.invoke_mk_upload(); } }); }
        { let w = weak.clone(); t3.start(slint::TimerMode::SingleShot, std::time::Duration::from_millis(10000), move || { if let Some(a) = w.upgrade() { println!("after upload: {}", a.get_mk_text()); let _ = a.hide(); } }); }
        Some((t1, t2, t3))
    } else { None };
    redraw();
    if let Some(window) = sim { return simulate(&app, &window, &view, &doc, &ed, &drag, &plan); }
    app.run().unwrap();
    drop(auto_timers);
}


/// `--simulate`: drive the real window with scripted pointer events (no mouse needed) and check what happened.
fn simulate(app: &App, window: &Rc<MinimalSoftwareWindow>, view: &Rc<RefCell<View>>, doc: &Rc<RefCell<Doc>>, ed: &Rc<RefCell<Editor>>, drag: &Rc<RefCell<Drag>>, plan: &Rc<RefCell<Option<(laser::LaserPlan, laser::LParams)>>>) {
    use slint::platform::{PointerEventButton, WindowEvent};
    use slint::LogicalPosition;
    let _ = drag;
    app.set_snap(false);
    { let mut px = vec![slint::platform::software_renderer::PremultipliedRgbaColor::default(); 1280 * 800]; window.draw_if_needed(|r| { r.render(&mut px, 1280); }); }
    view.borrow_mut().size = (app.get_canvas_w().round() as u32, app.get_canvas_h().round() as u32); // the canvas on screen (what the canvas-size callback reports in a real window)
    let (ox, oy) = (app.get_canvas_ox(), app.get_canvas_oy());    // top left of the canvas in the window
    let at = |mm: Pt| { let v = view.borrow(); let d = doc.borrow(); let xf = Xf { w: v.size.0 as f64, h: v.size.1 as f64, base: fit(d.size, v.size.0, v.size.1) * v.zoom, pan: v.pan }; let q = xf.px(mm); LogicalPosition::new(ox + q.0 as f32, oy + q.1 as f32) };
    let base = { let v = view.borrow(); fit(doc.borrow().size, v.size.0, v.size.1) };
    let ev = |e: WindowEvent| { window.dispatch_event(e); };
    let settle = || { let mut px = vec![slint::platform::software_renderer::PremultipliedRgbaColor::default(); 1280 * 800]; window.draw_if_needed(|r| { r.render(&mut px, 1280); }); };
    let drag_px = |from: LogicalPosition, dx: f32, dy: f32| {
        ev(WindowEvent::PointerMoved { position: from });
        ev(WindowEvent::PointerPressed { position: from, button: PointerEventButton::Left });
        for k in 1..=6 { ev(WindowEvent::PointerMoved { position: LogicalPosition::new(from.x + dx * k as f32 / 6.0, from.y + dy * k as f32 / 6.0) }); }
        ev(WindowEvent::PointerReleased { position: LogicalPosition::new(from.x + dx, from.y + dy), button: PointerEventButton::Left });
        settle();
    };
    let click = |pos: LogicalPosition| { ev(WindowEvent::PointerMoved { position: pos }); ev(WindowEvent::PointerPressed { position: pos, button: PointerEventButton::Left }); ev(WindowEvent::PointerReleased { position: pos, button: PointerEventButton::Left }); settle(); };
    let bbox = |i: usize| doc.borrow().shapes.shapes[i].bbox();
    settle();
    let mut ok = true;
    let mut check = |name: &str, cond: bool| { println!("{} {name}", if cond { "ok  " } else { "FAIL" }); ok &= cond; };

    // 1. a click selects the circle (shape 1), a click on empty space clears the selection
    click(at((10.0, 0.0)));
    check("click selects the circle", ed.borrow().sel == vec![1]);
    click(at((-55.0, 35.0)));
    check("click on empty space clears", ed.borrow().sel.is_empty());
    click(at((10.0, 0.0)));
    let before = bbox(1);

    // 2. dragging the circle 60 px to the right moves it by 60 px worth of mm and costs one undo step
    drag_px(at((10.0, 0.0)), 60.0, 0.0);
    let after = bbox(1);
    check("drag moves the shape by the dragged distance", ((after.0 - before.0) - 60.0 / base).abs() < 0.05 && (after.1 - before.1).abs() < 0.05);
    check("one undo step", ed.borrow().hist.can_undo());
    check("the move kept the selection", ed.borrow().sel == vec![1]);
    check("toolpath was recomputed after the drop", app.get_segments() != "0");
    { let b0 = bbox(1); app.invoke_nudge(3.0, 0.0); settle();
      let b1 = bbox(1); app.invoke_nudge(-3.0, 0.0); settle();
      check("arrow nudge moves the selection by the given mm", ((b1.0 - b0.0) - 3.0).abs() < 1e-6 && (bbox(1).0 - b0.0).abs() < 1e-6);
      click(at((10.0, 0.0))); let n = doc.borrow().shapes.shapes.len(); app.invoke_duplicate(); settle();
      check("duplicate adds a copy and selects it", doc.borrow().shapes.shapes.len() == n + 1 && ed.borrow().sel == vec![n]);
      app.invoke_edit_undo(); settle(); check("undo removes the copy", doc.borrow().shapes.shapes.len() == n);
      click(at((10.0, 0.0)));
      { let pr = |pos: LogicalPosition| ev(WindowEvent::PointerMoved { position: pos });
        let (c0, c1) = (at((70.0, -45.0)), at((-70.0, 45.0)));
        ed.borrow_mut().sel.clear();
        let _ = &pr;
        app.invoke_canvas_down(c0.x, c0.y, true);
        for k in 1..=6 { let f = k as f32 / 6.0; app.invoke_canvas_move(c0.x + (c1.x - c0.x) * f, c0.y + (c1.y - c0.y) * f, true); }
        settle();
        app.invoke_canvas_up(c1.x, c1.y); settle();
        check("shift-drag box selects the shapes it touches", ed.borrow().sel.len() == doc.borrow().shapes.shapes.len()); }
      { add_shape(&mut doc.borrow_mut(), &mut ed.borrow_mut(), 0, 30.0, 20.0, 0.0, 0.0, 0.0); let k = ed.borrow().sel[0];
        { let d = doc.borrow(); show_layer(&app, &d, &ed.borrow()); }
        let was = doc.borrow().shapes.shapes[k].rings[0].len();
        app.set_sel_r("5".into()); app.invoke_set_radius(); settle();
        check("a rectangle's corner radius can be changed in place", app.get_sel_round() && doc.borrow().shapes.shapes[k].rings[0].len() > was && corner_radius(&doc.borrow().shapes.shapes[k]).map_or(false, |r| (r - 5.0).abs() < 1e-6));
        app.invoke_edit_undo(); app.invoke_edit_undo(); settle(); }
      app.invoke_select_all(); settle();
      check("select all picks every shape", ed.borrow().sel.len() == doc.borrow().shapes.shapes.len() && ed.borrow().sel.len() >= 2);
      app.invoke_align(0); settle();
      { let d = doc.borrow(); let l: Vec<f64> = d.shapes.shapes.iter().map(|s| s.bbox().0).collect(); check("align left puts every left edge on the same line", l.iter().all(|x| (x - l[0]).abs() < 1e-6)); }
      app.invoke_edit_undo(); settle(); app.invoke_select_all(); settle();
      app.invoke_align(4); settle();
      { let d = doc.borrow(); let m: Vec<f64> = d.shapes.shapes.iter().map(|s| { let b = s.bbox(); (b.1 + b.3) / 2.0 }).collect(); check("align middle puts every centre on one height", m.iter().all(|x| (x - m[0]).abs() < 1e-6)); }
      app.invoke_edit_undo(); settle();
      app.invoke_edit_undo(); app.invoke_edit_undo(); settle(); click(at((10.0, 0.0))); }
    { let (b0, n0) = (bbox(1), ed.borrow().hist.can_undo());
      let from = at((b0.0 + 5.0, (b0.1 + b0.3) / 2.0));
      ev(WindowEvent::PointerMoved { position: from }); ev(WindowEvent::PointerPressed { position: from, button: PointerEventButton::Left });
      for k in 1..=4 { ev(WindowEvent::PointerMoved { position: LogicalPosition::new(from.x + 20.0 * k as f32, from.y) }); }
      settle();
      let moved = (bbox(1).0 - b0.0).abs() > 1.0;
      app.invoke_edit_cancel();
      ev(WindowEvent::PointerMoved { position: LogicalPosition::new(from.x + 200.0, from.y) }); ev(WindowEvent::PointerReleased { position: LogicalPosition::new(from.x + 200.0, from.y), button: PointerEventButton::Left }); settle();
      check("Esc puts a dragged shape back and records nothing", moved && (bbox(1).0 - b0.0).abs() < 1e-9 && ed.borrow().hist.can_undo() == n0); }
    check("a CNC toolpath makes G-code available", app.get_gcode_ready() && app.get_cnc_hint().contains("Z-Null"));
    app.set_tool("4".into()); app.invoke_fields_changed(); settle();
    check("changing a CNC field withdraws the G-code until it is recomputed", !app.get_gcode_ready());
    app.invoke_generate(); settle();
    check("recomputing brings the CNC G-code back", app.get_gcode_ready());
    app.invoke_gview_show(); settle();
    check("G-code view opens for a CNC job with stats and no warnings", app.get_gview_open() && app.get_gview_text().contains("M3") && app.get_gview_stats().contains("Z -") && app.get_gview_warn().is_empty());
    if let Ok(path) = std::env::var("GVIEW_SHOT") { window.request_redraw(); let mut px = vec![slint::platform::software_renderer::PremultipliedRgbaColor::default(); 1280 * 800]; window.draw_if_needed(|r| { r.render(&mut px, 1280); });
        let mut img = image::RgbaImage::new(1280, 800); for (i, p) in px.iter().enumerate() { img.put_pixel((i % 1280) as u32, (i / 1280) as u32, image::Rgba([p.red, p.green, p.blue, p.alpha])); } img.save(path).unwrap(); }
    app.invoke_gview_close(); settle();
    check("G-code view closes again", !app.get_gview_open());
    app.invoke_edit_undo(); settle();
    let back = bbox(1);
    check("undo puts it back", (back.0 - before.0).abs() < 1e-6 && (back.2 - before.2).abs() < 1e-6);
    app.invoke_edit_redo(); settle();

    // 3. a corner handle doubles the circle about the opposite corner
    ed.borrow_mut().sel = vec![1];
    let bb = bbox(1); let (w0, h0) = (bb.2 - bb.0, bb.3 - bb.1);
    let corner = at((bb.2, bb.1)); // bottom right on screen
    drag_px(corner, (w0 * base) as f32, (h0 * base) as f32);
    let nb = bbox(1);
    check("corner handle scales to twice the size", ((nb.2 - nb.0) / w0 - 2.0).abs() < 0.02 && ((nb.3 - nb.1) / h0 - 2.0).abs() < 0.02);
    check("the opposite corner stays", (nb.0 - bb.0).abs() < 0.05 && (nb.3 - bb.3).abs() < 0.05);

    // 4. the rotation knob turns a rectangle by a quarter
    ed.borrow_mut().sel = vec![0];
    let r0 = bbox(0); let (rw, rh) = (r0.2 - r0.0, r0.3 - r0.1);
    let c = ((r0.0 + r0.2) / 2.0, (r0.1 + r0.3) / 2.0);
    let knob = { let v = view.borrow(); let d = doc.borrow(); let xf = Xf { w: v.size.0 as f64, h: v.size.1 as f64, base: fit(d.size, v.size.0, v.size.1) * v.zoom, pan: v.pan };
        let k = handle_px(r0, &xf, Handle::Rotate, 26.0); LogicalPosition::new(ox + k.0 as f32, oy + k.1 as f32) };
    let centre_px = at(c);
    // from the knob (straight above the middle) to a point straight left of the middle: a quarter turn anticlockwise
    let (kx, ky) = (knob.x, knob.y); let r = centre_px.y - ky;
    drag_px(knob, (centre_px.x - r) - kx, centre_px.y - ky);
    let rb = bbox(0);
    check("rotation knob turns the shape a quarter", ((rb.2 - rb.0) - rh).abs() < 0.05 && ((rb.3 - rb.1) - rw).abs() < 0.05);

    // 5. dragging empty space pans the view and leaves the shapes alone
    ed.borrow_mut().sel.clear();
    let (p0, snapshot) = (view.borrow().pan, doc.borrow().shapes.clone());
    drag_px(at((-55.0, 35.0)), 40.0, 25.0);
    let p1 = view.borrow().pan;
    check("empty-space drag pans", (p1.0 - p0.0 - 40.0).abs() < 0.5 && (p1.1 - p0.1 - 25.0).abs() < 0.5);
    check("pan leaves the shapes alone", doc.borrow().shapes.shapes.iter().zip(&snapshot.shapes).all(|(a, b)| a.rings == b.rings));
    check("a pan is no undo step", { let n = ed.borrow().hist.can_undo(); n });

    // 6. a tiny wobble while clicking does not move anything
    let s1 = doc.borrow().shapes.clone();
    drag_px(at((10.0, 0.0)), 2.0, 1.0);
    check("a 2 px wobble is a click, not a move", doc.borrow().shapes.shapes.iter().zip(&s1.shapes).all(|(a, b)| a.rings == b.rings));
    // 7. laser mode: preview, stale G-code protection
    app.set_machine(1); app.invoke_machine_changed(); settle();
    check("laser preview is computed on the switch", app.get_valid() && app.get_gcode_ready() && app.get_segments() != "0");
    app.set_l_power("100".into()); app.invoke_fields_changed(); settle();
    check("changing a laser field withdraws the G-code until the preview is recomputed", !app.get_gcode_ready());
    app.invoke_generate(); settle();
    check("recomputing brings it back", app.get_gcode_ready());
    app.invoke_gview_show(); settle();
    check("G-code view opens for a laser job", app.get_gview_open() && app.get_gview_stats().contains("Strecken") && app.get_gview_warn().is_empty());
    app.invoke_gview_close(); settle();
    app.set_l_power("abc".into()); app.invoke_fields_changed(); settle();
    check("a bad value disables the button and the G-code", !app.get_valid() && !app.get_gcode_ready() && app.get_l_bad().row_data(0) == Some(true));
    app.invoke_laser_reset(0); app.invoke_fields_changed(); settle();
    check("reset writes the last valid value back", app.get_l_power() == "100" && app.get_valid());
    app.invoke_generate(); ed.borrow_mut().sel = vec![1]; drag_px(at((10.0, 0.0)), 30.0, 0.0);
    check("moving a shape in laser mode recomputes the plan", app.get_gcode_ready());
    app.set_l_mode(1); app.invoke_fields_changed(); settle(); app.invoke_generate(); settle();
    check("fill mode hatches the shapes", app.get_gcode_ready() && app.get_segments().parse::<usize>().unwrap_or(0) > 50);
    app.set_l_angle("200".into()); app.invoke_fields_changed(); settle();
    check("a bad hatch angle is caught in fill mode", !app.get_valid());
    app.set_l_angle("0".into()); app.set_l_mode(0); app.invoke_fields_changed(); settle(); app.invoke_generate(); settle();
    ed.borrow_mut().sel = vec![0]; app.invoke_set_layer(1); settle();
    check("a shape can be put on layer 2; its fields show up", doc.borrow().shapes.shapes[0].layer == 1 && app.get_l_used().row_data(1) == Some(true));
    app.invoke_generate(); settle();
    check("a layered job is planned", app.get_gcode_ready() && plan.borrow().as_ref().map_or(false, |(pl, _)| pl.parts.len() == 2));
    app.set_l_power2("abc".into()); app.invoke_fields_changed(); settle();
    check("a bad layer 2 value blocks the job", !app.get_valid() && app.get_l_bad().row_data(11) == Some(true));
    app.invoke_laser_reset(11); app.invoke_fields_changed(); settle();
    app.invoke_edit_undo(); settle();
    check("undo takes the shape off layer 2 again", doc.borrow().shapes.shapes[0].layer == 0 && app.get_l_used().row_data(1) == Some(false) && app.get_valid());
    println!("{}", if ok { "alle Prüfungen bestanden" } else { "FEHLER" });
    if !ok { std::process::exit(1); }
}

#[cfg(test)]
mod tests {
    #[test]
    fn durations_read_like_a_person_says_them() {
        assert_eq!(human_duration(0.0), "0 s");
        assert_eq!(human_duration(45.4), "45 s");
        assert_eq!(human_duration(750.0), "12 min 30 s");
        assert_eq!(human_duration(3600.0), "1 h 00 min");
        assert_eq!(human_duration(7500.0), "2 h 05 min");
    }

    #[test]
    fn resizing_a_rounded_rectangle_keeps_its_radius() {
        let mut d = two_squares(); let mut ed = Editor::new();
        add_shape(&mut d, &mut ed, 0, 30.0, 20.0, 5.0, -4.0, 4.0);
        let i = ed.sel[0];
        let tf = Tf::Scale((5.0, -4.0), 2.0, 0.75);
        let moved = apply_tf(&[(i, d.shapes.shapes[i].clone())], &tf);
        let k = keep_corners(&d.shapes.shapes[i], moved[0].1.clone());
        let b = k.bbox(); assert!(((b.2 - b.0) - 60.0).abs() < 1e-6 && ((b.3 - b.1) - 15.0).abs() < 1e-6);
        assert!((corner_radius(&k).unwrap() - 4.0).abs() < 1e-6, "the radius does not scale with the box");
        assert!(corner_radius(&moved[0].1).is_none(), "plain scaling does distort it");
        assert!(transform_selected(&mut d, &mut ed, Xform::Scale(1.5)));
        assert!((corner_radius(&d.shapes.shapes[i]).unwrap() - 4.0).abs() < 1e-6);
        assert!(transform_selected(&mut d, &mut ed, Xform::MirrorH) && transform_selected(&mut d, &mut ed, Xform::Move(3.0, 3.0)));
        assert!((corner_radius(&d.shapes.shapes[i]).unwrap() - 4.0).abs() < 1e-6);
    }
    #[test]
    fn corner_radius_is_found_and_changed() {
        let mut d = two_squares(); let mut ed = Editor::new();
        add_shape(&mut d, &mut ed, 0, 30.0, 20.0, 5.0, -4.0, 4.0);
        let i = ed.sel[0];
        assert!((corner_radius(&d.shapes.shapes[i]).unwrap() - 4.0).abs() < 1e-6);
        assert!(set_corner_radius(&mut d, &mut ed, 0.0));
        assert_eq!(corner_radius(&d.shapes.shapes[i]), Some(0.0));
        assert!(set_corner_radius(&mut d, &mut ed, 50.0), "too large is limited to half the short side");
        assert!((corner_radius(&d.shapes.shapes[i]).unwrap() - 10.0).abs() < 1e-6);
        let b = d.shapes.shapes[i].bbox(); assert!((b.0 - -10.0).abs() < 1e-9 && (b.2 - 20.0).abs() < 1e-9);
        add_shape(&mut d, &mut ed, 1, 10.0, 10.0, 0.0, 0.0, 0.0);
        let c = ed.sel[0];
        assert_eq!(corner_radius(&d.shapes.shapes[c]), None, "a circle has no corners");
        assert!(!set_corner_radius(&mut d, &mut ed, 2.0));
    }
    #[test]
    fn feed_plunge_depth_per_pass_and_spindle_are_checked_and_reach_the_toolpath() {
        let mut f = form(OUTSIDE, "3.175", "1.0", "3.0");
        for (i, bad) in [(6, "5"), (6, "abc"), (7, "2000"), (8, "0.01"), (9, "0"), (9, "120")] { let mut g = form(OUTSIDE, "3.175", "1.0", "3.0"); g.v[i] = bad.into(); assert!(validate(&g).is_err(), "{i} {bad}"); }
        let mut g = form(OUTSIDE, "3.175", "1.0", "30.0"); g.v[8] = "0.1".into(); assert!(validate(&g).unwrap_err()[8].as_ref().unwrap().contains("Durchgänge"), "300 passes");
        f.v[6] = "120,5".into(); f.v[7] = "80".into(); f.v[8] = "1.5".into(); f.v[9] = "40".into();
        let p = validate(&f).unwrap();
        assert_eq!((p.feed, p.plunge, p.step_down, p.spindle), (120.5, 80.0, 1.5, 40.0));
        let doc = doc_of("<rect x='20' y='20' width='40' height='30' fill='none' stroke='black'/>", 120.0, 80.0);
        let (_, _, tp, st) = compute_full(&doc, &f).unwrap();
        let g = cncjob::gcode(&tp, &st, "t");
        assert!(g.contains("M3 P40"), "{g}");
        assert!(g.contains("F120.5") && g.contains("F80"), "feeds in the file");
        assert!(g.contains("Z-1.50") && g.contains("Z-3.00"), "two passes of 1.5 mm");
        assert!(g.contains(";work_speed(mm/minute): 120.5"));
        // the spindle line of the default stays what the reference writes
        let (_, _, tp0, st0) = compute_full(&doc, &form(OUTSIDE, "3.175", "1.0", "3.0")).unwrap();
        assert!(cncjob::gcode(&tp0, &st0, "t").contains("M3 P100"));
    }

    #[test]
    fn the_photo_view_maps_clicks_to_photo_pixels_and_back() {
        let ps = (1200u32, 900u32);
        let r = calib_rect(ps, (120.0, 80.0));
        assert!(((r.2 - r.0) / (r.3 - r.1) - 1200.0 / 900.0).abs() < 1e-9, "aspect kept");
        assert!((r.0 + r.2).abs() < 1e-9 && (r.1 + r.3).abs() < 1e-9, "centred");
        assert!(r.2 - r.0 <= 200.0 + 1e-9 && r.3 - r.1 <= 200.0 + 1e-9);
        assert_eq!(mm_to_photo(r, ps, (r.0, r.3)), (0.0, 0.0), "top left corner of the picture");
        let q = mm_to_photo(r, ps, (r.2, r.1)); assert!((q.0 - 1200.0).abs() < 1e-9 && (q.1 - 900.0).abs() < 1e-9);
        let m = photo_to_mm(r, ps, (300.0, 450.0)); let back = mm_to_photo(r, ps, m);
        assert!((back.0 - 300.0).abs() < 1e-9 && (back.1 - 450.0).abs() < 1e-9);
    }
    #[test]
    fn a_backdrop_needs_four_sane_corners_and_lands_centred_on_the_offset() {
        let img = image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(400, 300, image::Rgba([200, 150, 90, 255])));
        let mut b = make_backdrop(&img);
        assert!(place_backdrop(&mut b, 100.0, 80.0).is_err(), "no corners yet");
        b.pts = vec![(0.0, 0.0), (400.0, 300.0), (400.0, 0.0), (0.0, 300.0)];
        assert!(place_backdrop(&mut b, 100.0, 80.0).is_err(), "crossed corners");
        b.pts = vec![(10.0, 10.0), (390.0, 10.0), (390.0, 290.0), (10.0, 290.0)];
        place_backdrop(&mut b, 100.0, 80.0).unwrap();
        assert!(!b.calib);
        let v = back_view(&b, (120.0, 80.0), (5.0, -3.0)).unwrap();
        assert_eq!(v.rect, (-45.0, -43.0, 55.0, 37.0));
        assert!(v.alpha < 1.0 && v.dots.is_empty());
        b.show = false; assert!(back_view(&b, (120.0, 80.0), (0.0, 0.0)).is_none());
        b.calib = true; b.show = true; b.pts = vec![(0.0, 0.0)];
        assert_eq!(back_view(&b, (120.0, 80.0), (0.0, 0.0)).unwrap().dots.len(), 1);
    }

    use super::*;
    const LINE: i32 = 0;
    const OUTSIDE: i32 = 1;
    const INSIDE: i32 = 2;
    const POCKET: i32 = 3;
    fn form(mode: i32, tool: &str, stepover: &str, depth: &str) -> Form {
        Form { mode, dir: 0, v: [tool.into(), stepover.into(), depth.into(), "0".into(), "4".into(), "1".into(), "300".into(), "300".into(), "1".into(), "100".into()] }
    }
    fn doc_of(shapes: &str, w: f64, h: f64) -> Doc {
        load_doc(&format!("<svg xmlns='http://www.w3.org/2000/svg' width='{w}mm' height='{h}mm' viewBox='0 0 {w} {h}'>{shapes}</svg>"), "test").unwrap()
    }
    fn rect_doc(w: f64, h: f64) -> Doc { doc_of(&format!("<rect x='{}' y='{}' width='{w}' height='{h}' fill='none' stroke='black'/>", 60.0 - w / 2.0, 40.0 - h / 2.0), 120.0, 80.0) }
    fn max_x(s: &Scene) -> f64 { s.cuts.iter().chain(s.tabs.iter()).flat_map(|s| [s.0 .0, s.1 .0]).fold(f64::MIN, f64::max) }

    #[test]
    fn form_values_drive_the_toolpath() {
        let doc = star_doc();
        let (base, t0) = compute(&doc, &form(POCKET, "3.175", "1.0", "2.0")).unwrap();
        let (wide, _) = compute(&doc, &form(POCKET, "3.175", "2.0", "2.0")).unwrap();
        let (shallow, t1) = compute(&doc, &form(POCKET, "3,175", "1.0", "1.0")).unwrap();
        assert!(wide.cuts.len() < base.cuts.len(), "larger step-over means fewer rows");
        assert_eq!(base.cuts.len(), shallow.cuts.len(), "depth passes repeat the same XY moves, which the preview shows once");
        assert!(t1 < t0, "deeper means more passes and more time");
        assert_eq!(base.tool_d, 3.175);
    }
    #[test]
    fn every_mode_makes_a_different_path() {
        let doc = star_doc();
        let n = |m| compute(&doc, &form(m, "3.175", "1.0", "1.0")).unwrap().0.cuts.len();
        let counts = [n(LINE), n(OUTSIDE), n(INSIDE), n(POCKET)];
        for i in 0..4 { for j in i + 1..4 { assert_ne!(counts[i], counts[j], "modes {i} and {j} gave the same count: {counts:?}"); } }
    }
    #[test]
    fn inside_stays_inside_and_outside_stays_outside_the_design() {
        let doc = rect_doc(80.0, 40.0);
        let mx = |m| max_x(&compute(&doc, &form(m, "3.175", "1.0", "1.0")).unwrap().0);
        assert!((mx(LINE) - 40.0).abs() < 0.01);
        assert!((mx(OUTSIDE) - (40.0 + 1.5875)).abs() < 0.01);
        assert!((mx(INSIDE) - (40.0 - 1.5875)).abs() < 0.01);
    }
    #[test]
    fn a_tool_that_does_not_fit_is_reported() {
        let doc = rect_doc(6.0, 6.0);
        assert!(compute(&doc, &form(INSIDE, "8", "1", "1")).unwrap_err().contains("größer als die Form"));
        assert!(compute(&doc, &form(OUTSIDE, "8", "1", "1")).is_ok(), "outside always has room");
    }
    #[test]
    fn a_plate_with_a_hole_is_cut_round_the_hole() {
        // outer 60x40 and an inner 10x10 hole drawn as one even-odd path
        let doc = doc_of("<path fill-rule='evenodd' fill='none' stroke='black' d='M30 20H90V60H30Z M55 35H65V45H55Z'/>", 120.0, 80.0);
        let (s, _) = compute(&doc, &form(INSIDE, "3.175", "1", "1")).unwrap();
        // two rings: the plate shrinks, the hole grows. Rightmost X of the hole ring is 5 + r, of the plate 30 - r
        let xs: Vec<f64> = s.cuts.iter().flat_map(|s| [s.0 .0, s.1 .0]).collect();
        assert!(xs.iter().any(|x| (x - (5.0 + 1.5875)).abs() < 0.01), "no ring round the hole");
        assert!(xs.iter().any(|x| (x - (30.0 - 1.5875)).abs() < 0.01), "no inset plate ring");
    }
    #[test]
    fn pocket_leaves_islands_standing() {
        let doc = doc_of("<path fill-rule='evenodd' fill='none' stroke='black' d='M30 20H90V60H30Z M55 35H65V45H55Z'/>", 120.0, 80.0);
        let (s, _) = compute(&doc, &form(POCKET, "3.175", "1", "1")).unwrap();
        let mut sampled = 0;
        for (a, b) in &s.cuts {
            let n = ((b.0 - a.0).hypot(b.1 - a.1) / 0.1).ceil().max(1.0) as usize;
            for i in 0..=n {
                let t = i as f64 / n as f64; let (x, y) = (a.0 + (b.0 - a.0) * t, a.1 + (b.1 - a.1) * t);
                assert!((x.abs() - 5.0).max(0.0).hypot((y.abs() - 5.0).max(0.0)) >= 1.5875 - 0.01, "cut at ({x}, {y}) is inside the hole");
                sampled += 1;
            }
        }
        assert!(sampled > 100);
    }
    #[test]
    fn an_empty_tab_count_means_no_tabs() {
        let mut f = form(OUTSIDE, "3", "1", "2"); f.v[3] = "".into();
        assert!(validate(&f).unwrap().tabs.count == 0);
    }
    #[test]
    fn tabs_show_up_as_their_own_stretches() {
        let doc = rect_doc(80.0, 40.0);
        let mut f = form(OUTSIDE, "3.175", "1", "3");
        f.v[3] = "4".into(); f.v[4] = "5".into(); f.v[5] = "1".into();
        let (s, _) = compute(&doc, &f).unwrap();
        let tab_len: f64 = s.tabs.iter().map(|(a, b)| (b.0 - a.0).hypot(b.1 - a.1)).sum();
        assert!((tab_len - 20.0).abs() < 0.05, "4 tabs of 5 mm = 20 mm, got {tab_len}");
        let (plain, _) = compute(&doc, &form(OUTSIDE, "3.175", "1", "3")).unwrap();
        assert!(plain.tabs.is_empty());
    }
    #[test]
    fn rapids_are_collected() {
        let (s, _) = compute(&star_doc(), &form(POCKET, "3.175", "1", "1")).unwrap();
        assert!(!s.rapids.is_empty());
    }
    #[test]
    fn climb_and_conventional_differ_only_in_direction() {
        let doc = rect_doc(80.0, 40.0);
        let mut a = form(OUTSIDE, "3.175", "1", "1"); a.dir = 0;
        let mut b = form(OUTSIDE, "3.175", "1", "1"); b.dir = 1;
        let (sa, ta) = compute(&doc, &a).unwrap();
        let (sb, tb) = compute(&doc, &b).unwrap();
        assert_eq!(sa.cuts.len(), sb.cuts.len());
        assert!((ta - tb).abs() < 1.0);
        assert_ne!(sa.cuts[1], sb.cuts[1], "the order of the segments reverses");
    }
    #[test]
    fn import_checks_the_file() {
        assert!(load_doc("kein svg", "x").is_err());
        assert!(load_doc("<svg xmlns='http://www.w3.org/2000/svg' width='10mm' height='10mm'/>", "x").unwrap_err().contains("Keine Pfade"));
        assert!(load_doc("<svg xmlns='http://www.w3.org/2000/svg' width='5000mm' height='10mm'><rect width='5' height='5'/></svg>", "x").unwrap_err().contains("plausibel"));
        let d = load_doc("<svg xmlns='http://www.w3.org/2000/svg' width='100mm' height='50mm'><rect width='50' height='20'/></svg>", "x").unwrap();
        assert!((d.size.0 - 100.0).abs() < 0.01 && (d.size.1 - 50.0).abs() < 0.01);
    }
    #[test]
    fn bad_input_is_reported() {
        let doc = star_doc();
        let bad = |m, t: &str, s: &str, d: &str| compute(&doc, &form(m, t, s, d)).is_err();
        assert!(bad(POCKET, "abc", "1", "1"));
        assert!(bad(POCKET, "3", "0", "1"));
        assert!(bad(POCKET, "3", "1", "-1"));
        assert!(bad(POCKET, "3", "4", "1"), "step-over above the tool diameter leaves uncut strips");
        assert!(bad(POCKET, "", "1", "1"));
        assert!(bad(POCKET, "3", "1", "1e9"));
        assert!(bad(POCKET, "NaN", "1", "1"));
        // the step-over only matters for a pocket, the tool only from Außen on
        assert!(!bad(OUTSIDE, "3", "abc", "1"));
        assert!(!bad(INSIDE, "3", "abc", "1"));
        assert!(!bad(LINE, "abc", "abc", "1"));
        // tabs: count 0..=50; width and height only checked when there are tabs; height below the depth
        let mut f = form(OUTSIDE, "3", "1", "2"); f.v[3] = "x".into(); assert!(validate(&f).is_err());
        f.v[3] = "51".into(); assert!(validate(&f).is_err());
        f.v[3] = "0".into(); f.v[4] = "abc".into(); assert!(validate(&f).is_ok(), "width is ignored without tabs");
        f.v[3] = "3".into(); f.v[4] = "4".into(); f.v[5] = "2".into(); assert!(validate(&f).is_err(), "tab as tall as the cut");
        f.v[5] = "1".into(); assert!(validate(&f).is_ok());
        let mut p = form(POCKET, "3", "1", "2"); p.v[3] = "x".into(); assert!(validate(&p).is_ok(), "no tabs in pocket mode");
        assert_eq!(restore_stepover("3", "2"), "2");
        assert_eq!(restore_stepover("1.0", "3.175"), "1.0");
        assert_eq!(restore_tab_height("2", "2"), "1");
        assert_eq!(restore_tab_height("1", "3"), "1");
        let e = validate(&form(POCKET, "x", "4", "1")).err().unwrap();
        assert!(e[0].is_some() && e[2].is_none());
    }

    fn two_squares() -> Doc { doc_of("<rect x='20' y='20' width='40' height='40' fill='none' stroke='black'/><rect x='50' y='30' width='30' height='20' fill='none' stroke='black'/>", 120.0, 80.0) }
    #[test]
    fn clicking_selects_the_shape_under_the_pointer() {
        let d = two_squares();
        let mut sel = vec![];
        click_select(&d.shapes, &mut sel, (-30.0, 0.0), false); assert_eq!(sel, vec![0]);
        click_select(&d.shapes, &mut sel, (15.0, 0.0), true); assert_eq!(sel, vec![0, 1], "shift adds");
        click_select(&d.shapes, &mut sel, (15.0, 0.0), true); assert_eq!(sel, vec![0], "shift on a selected shape removes it");
        click_select(&d.shapes, &mut sel, (-30.0, 0.0), false); assert_eq!(sel, vec![0]);
        click_select(&d.shapes, &mut sel, (-55.0, 35.0), true); assert_eq!(sel, vec![0], "shift on empty space keeps the selection");
        click_select(&d.shapes, &mut sel, (-55.0, 35.0), false); assert!(sel.is_empty(), "plain click on empty space clears");
    }
    #[test]
    fn operations_change_what_the_toolpath_sees_and_can_be_undone() {
        let mut d = two_squares(); let mut ed = Editor::new();
        let outline = |d: &Doc| compute(d, &form(OUTSIDE, "3.175", "1", "1")).unwrap().0.cuts.iter().map(|(a, b)| (b.0 - a.0).hypot(b.1 - a.1)).sum::<f64>().round() as i64;
        let before = outline(&d);
        ed.sel = vec![0, 1];
        let msg = run_op(&mut d, &mut ed, 1).unwrap();
        assert!(msg.contains("1 Form"), "{msg}");
        assert_eq!(d.shapes.shapes.len(), 1); assert_eq!(ed.sel, vec![0], "the result stays selected");
        assert_eq!(d.design.len(), 1, "the canvas rings follow the shapes");
        assert_ne!(outline(&d), before, "the toolpath is computed from the notched shape");
        assert!(ed.hist.can_undo());
        assert!(undo_redo(&mut d, &mut ed, false)); assert_eq!(d.shapes.shapes.len(), 2); assert_eq!(outline(&d), before);
        assert!(undo_redo(&mut d, &mut ed, true)); assert_eq!(d.shapes.shapes.len(), 1); assert_ne!(outline(&d), before);
    }
    #[test]
    fn subtract_uses_the_first_selected_as_base_and_delete_works() {
        let mut d = two_squares(); let mut ed = Editor::new();
        let area = |d: &Doc| d.shapes.shapes.iter().map(|s| s.area()).sum::<f64>();
        ed.sel = vec![1, 0]; run_op(&mut d, &mut ed, 1).unwrap();
        assert!((area(&d) - (600.0 - 10.0 * 20.0)).abs() < 0.1, "base is the small rectangle: {}", area(&d));
        assert!(delete_selected(&mut d, &mut ed)); assert!(d.shapes.shapes.is_empty());
        assert!(undo_redo(&mut d, &mut ed, false)); assert_eq!(d.shapes.shapes.len(), 1);
    }
    #[test]
    fn a_bad_selection_changes_nothing() {
        let mut d = two_squares(); let mut ed = Editor::new(); ed.sel = vec![0];
        assert!(run_op(&mut d, &mut ed, 0).is_err());
        assert!(!ed.hist.can_undo() && d.shapes.shapes.len() == 2);
    }

    #[test]
    fn new_shapes_have_the_asked_size_and_position_and_are_selected() {
        let mut d = two_squares(); let mut ed = Editor::new();
        add_shape(&mut d, &mut ed, 0, 30.0, 20.0, 5.0, -4.0, 0.0);
        let b = d.shapes.shapes[2].bbox();
        assert!((b.0 - -10.0).abs() < 1e-9 && (b.2 - 20.0).abs() < 1e-9 && (b.1 - -14.0).abs() < 1e-9 && (b.3 - 6.0).abs() < 1e-9);
        assert_eq!(ed.sel, vec![2]);
        add_shape(&mut d, &mut ed, 1, 10.0, 99.0, 0.0, 0.0, 0.0);
        let c = &d.shapes.shapes[3]; assert!((c.area() - std::f64::consts::PI * 25.0).abs() < 0.3, "a circle ignores the height");
        add_shape(&mut d, &mut ed, 0, 20.0, 6.0, 0.0, 0.0, 3.0);
        assert_eq!(d.design.len(), 5);
        assert!(undo_redo(&mut d, &mut ed, false)); assert_eq!(d.shapes.shapes.len(), 4);
    }
    #[test]
    fn transforms_work_about_the_middle_of_the_selection() {
        let mut d = two_squares(); let mut ed = Editor::new();
        add_shape(&mut d, &mut ed, 0, 40.0, 10.0, 0.0, 0.0, 0.0);
        let bb = |d: &Doc| d.shapes.shapes[2].bbox();
        assert!(transform_selected(&mut d, &mut ed, Xform::Rotate(90.0)));
        let b = bb(&d); assert!((b.2 - b.0 - 10.0).abs() < 1e-6 && (b.3 - b.1 - 40.0).abs() < 1e-6, "{b:?}");
        transform_selected(&mut d, &mut ed, Xform::Scale(2.0));
        let b = bb(&d); assert!((b.2 - b.0 - 20.0).abs() < 1e-6 && (b.3 - b.1 - 80.0).abs() < 1e-6 && (b.0 + b.2).abs() < 1e-6);
        transform_selected(&mut d, &mut ed, Xform::Move(10.0, 5.0));
        let b = bb(&d); assert!((b.0 + b.2 - 20.0).abs() < 1e-6 && (b.1 + b.3 - 10.0).abs() < 1e-6);
        let a0 = d.shapes.shapes[2].area();
        transform_selected(&mut d, &mut ed, Xform::MirrorH); transform_selected(&mut d, &mut ed, Xform::MirrorV);
        assert!((d.shapes.shapes[2].area() - a0).abs() < 1e-6);
        assert!(d.shapes.shapes[2].hit((10.0, 5.0)), "mirrored about its own middle, not the origin: the shape stays put");
        ed.sel.clear(); assert!(!transform_selected(&mut d, &mut ed, Xform::Rotate(10.0)), "nothing selected, nothing changes");
        // a shape and its selection group keep their arrangement
        ed.sel = vec![0, 1]; let (a, b2) = (d.shapes.shapes[0].bbox(), d.shapes.shapes[1].bbox());
        transform_selected(&mut d, &mut ed, Xform::Rotate(360.0));
        let (a2, b3) = (d.shapes.shapes[0].bbox(), d.shapes.shapes[1].bbox());
        assert!((a.0 - a2.0).abs() < 1e-6 && (b2.3 - b3.3).abs() < 1e-6);
    }
    #[test]
    fn numbers_in_fields_are_checked() {
        assert_eq!(num("12,5", "x", 0.0, 20.0, " mm").unwrap(), 12.5);
        assert!(num("abc", "Breite", 0.0, 20.0, " mm").unwrap_err().starts_with("Breite"));
        assert!(num("21", "Breite", 0.0, 20.0, " mm").is_err() && num("NaN", "x", 0.0, 20.0, "").is_err());
    }

    #[test]
    fn a_saved_design_loads_back_the_same() {
        let mut d = two_squares(); let mut ed = Editor::new();
        add_shape(&mut d, &mut ed, 1, 12.0, 12.0, 0.0, 0.0, 0.0);
        ed.sel = vec![0, 2]; run_op(&mut d, &mut ed, 1).unwrap(); // a plate with a round hole
        let dir = std::env::temp_dir().join(format!("rustmaker-test-{}", std::process::id())); std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("out"); // no extension: .svg is added
        save_svg_file(&d, &path).unwrap();
        let back = read_svg_file(&dir.join("out.svg")).unwrap();
        let areas = |d: &Doc| { let mut a: Vec<i64> = d.shapes.shapes.iter().map(|s| (s.area() * 10.0).round() as i64).collect(); a.sort(); a };
        assert_eq!(areas(&back), areas(&d));
        assert_eq!(back.shapes.shapes.iter().map(|s| s.rings.len()).sum::<usize>(), d.shapes.shapes.iter().map(|s| s.rings.len()).sum::<usize>(), "the hole stays a hole");
        assert!((back.size.0 - 120.0).abs() < 0.01);
        let empty = Doc { shapes: Design::new((10.0, 10.0)), ..two_squares() };
        assert!(save_svg_file(&empty, &dir.join("e.svg")).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
