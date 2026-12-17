//! Raster engraving (laser): image -> burn bitmap -> scanline toolpath.
//!
//! Every rule below was reverse-engineered by black-box probing the reference engine on synthetic images
//! (see `oracle/run_oracle_raster.py` and the README). Scope: modes `bw` and `greyscale` with the
//! `greyscale-line` movement mode, horizontal scan, no flip/rotation, opaque images. Not covered: halftone,
//! `greyscale-dot`, vertical scan, brightness/contrast/whiteClip, alpha.
use serde_json::{json, Map, Value};

#[derive(Debug)]
pub enum Error { Image(String) }
impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result { match self { Error::Image(s) => write!(f, "image: {s}") } }
}
impl std::error::Error for Error {}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Mode { Bw, Greyscale, /// Dot screen at 45 degrees; the payload is the cell width in grid pixels (our own feature: no reference output exists).
    Halftone(u32) }

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum GreyConv { Luma, Luminance, Luster }

#[derive(Clone, Debug)]
pub struct RasterSettings {
    pub width_mm: f64,
    pub height_mm: f64,
    pub fill_interval: f64,
    pub mode: Mode,
    pub grey: GreyConv,
    pub invert: bool,
    pub bw_threshold: f64,
    /// Name of an error-diffusion kernel (greyscale mode only).
    pub algorithm: String,
    pub work_speed: f64,
    pub jog_speed: f64,
    pub power_percent: f64,
}
impl Default for RasterSettings {
    fn default() -> Self {
        Self { width_mm: 10.0, height_mm: 10.0, fill_interval: 0.14, mode: Mode::Bw, grey: GreyConv::Luma, invert: false,
            bw_threshold: 168.0, algorithm: "Atkinson".into(), work_speed: 2500.0, jog_speed: 2500.0, power_percent: 60.0 }
    }
}

fn kernel(name: &str) -> Option<Vec<Vec<f64>>> {
    let k = |rows: &[&[f64]], d: f64| rows.iter().map(|r| r.iter().map(|v| v / d).collect()).collect();
    Some(match name {
        "Atkinson" => k(&[&[0., 0., 1., 1.], &[1., 1., 1., 0.], &[0., 1., 0., 0.]], 8.),
        "Burkes" => k(&[&[0., 0., 0., 8., 4.], &[2., 4., 8., 4., 2.]], 32.),
        "FloydSteinburg" => k(&[&[0., 0., 7.], &[3., 5., 1.]], 16.),
        "JarvisJudiceNinke" => k(&[&[0., 0., 0., 7., 5.], &[3., 5., 7., 5., 3.], &[1., 3., 5., 3., 1.]], 48.),
        "Sierra2" => k(&[&[0., 0., 0., 4., 3.], &[1., 2., 3., 2., 1.]], 16.),
        "Sierra3" => k(&[&[0., 0., 0., 5., 3.], &[2., 4., 5., 4., 2.], &[0., 2., 3., 2., 0.]], 32.),
        "SierraLite" => k(&[&[0., 0., 2.], &[1., 1., 0.]], 4.),
        "Stucki" => k(&[&[0., 0., 0., 8., 4.], &[2., 4., 8., 4., 2.], &[1., 2., 4., 2., 1.]], 42.),
        _ => return None,
    })
}

/// Grey value of an RGB triple. The engine does NOT truncate or round: the grey value stays a float (names follow the engine, not Luban's JS preview).
fn to_grey(r: f64, g: f64, b: f64, c: GreyConv) -> f64 {
    match c {
        GreyConv::Luma => 0.3 * r + 0.59 * g + 0.11 * b,
        GreyConv::Luminance => 0.2126 * r + 0.7152 * g + 0.0722 * b,
        GreyConv::Luster => (r.max(g).max(b) + r.min(g).min(b)) / 2.0,
    }
}

/// Weights per output index: bilinear with corner-aligned mapping when enlarging, area average when shrinking.
fn axis_weights(src: usize, dst: usize) -> Vec<Vec<(usize, f64)>> {
    (0..dst).map(|i| {
        if dst >= src {
            let u = if dst == 1 { 0.0 } else { i as f64 * (src as f64 - 1.0) / (dst as f64 - 1.0) };
            let x0 = u.floor(); let f = u - x0; let x0 = x0 as usize;
            if f == 0.0 || x0 + 1 >= src { vec![(x0.min(src - 1), 1.0)] } else { vec![(x0, 1.0 - f), (x0 + 1, f)] }
        } else {
            let a = i as f64 * src as f64 / dst as f64; let b = (i + 1) as f64 * src as f64 / dst as f64;
            (a as usize..(b.ceil() as usize).min(src)).filter_map(|s| {
                let w = ((s + 1) as f64).min(b) - (s as f64).max(a);
                (w > 1e-12).then(|| (s, w / (b - a)))
            }).collect()
        }
    }).collect()
}

fn resize(img: &[f64], sw: usize, sh: usize, nx: usize, ny: usize) -> Vec<f64> {
    let (wx, wy) = (axis_weights(sw, nx), axis_weights(sh, ny));
    let mut tmp = vec![0.0; nx * sh];
    for y in 0..sh { for i in 0..nx { tmp[y * nx + i] = wx[i].iter().map(|&(s, w)| img[y * sw + s] * w).sum(); } }
    let mut out = vec![0.0; nx * ny];
    for j in 0..ny { for i in 0..nx { out[j * nx + i] = wy[j].iter().map(|&(s, w)| tmp[s * nx + i] * w).sum(); } }
    out
}

/// Ordered halftone: a 45 degree screen of dots, darker grey gives bigger dots (a pixel burns when the darkness exceeds
/// the screen's threshold there). `cell` is the dot pitch in pixels.
fn halftone(grey: &[f64], w: usize, h: usize, cell: f64) -> Vec<bool> {
    let (c, sn) = (std::f64::consts::FRAC_1_SQRT_2, std::f64::consts::FRAC_1_SQRT_2);
    let mut out = vec![false; w * h];
    for y in 0..h { for x in 0..w {
        let (fx, fy) = (x as f64 + 0.5, y as f64 + 0.5);
        let (u, v) = ((fx * c + fy * sn) / cell, (-fx * sn + fy * c) / cell);
        let t = ((std::f64::consts::TAU * u).cos() + (std::f64::consts::TAU * v).cos()) / 4.0 + 0.5; // 1 at a dot centre, 0 between
        let dark = 1.0 - grey[y * w + x] / 255.0;
        out[y * w + x] = dark > 1e-9 && dark >= 1.0 - t;
    } }
    out
}

/// Serpentine error diffusion; floats are not rounded, values are clamped to 0..255 after each accumulation,
/// a pixel is white when `>= 127.5`. Returns true for black (= burn).
fn dither(grey: &[f64], w: usize, h: usize, m: &[Vec<f64>]) -> Vec<bool> {
    let mut g = grey.to_vec();
    let mw = m[0].len();
    let off = (1..mw).find(|&k| m[0][k] > 0.0).map(|k| k as isize - 1).unwrap_or(0);
    let mut burn = vec![false; w * h];
    for y in 0..h {
        let rev = y % 2 == 1;
        for step in 0..w {
            let x = if rev { w - 1 - step } else { step };
            let o = g[y * w + x];
            let white = o >= 127.5;
            burn[y * w + x] = !white;
            let err = o - if white { 255.0 } else { 0.0 };
            for (j, row) in m.iter().enumerate() { for (i, &c) in row.iter().enumerate() {
                if c <= 0.0 { continue; }
                let dx = i as isize - off;
                let x2 = if rev { x as isize - dx } else { x as isize + dx };
                let y2 = y + j;
                if x2 >= 0 && (x2 as usize) < w && y2 < h {
                    let p = &mut g[y2 * w + x2 as usize];
                    *p = (*p + c * err).clamp(0.0, 255.0);
                }
            } }
        }
    }
    burn
}

/// Burn bitmap on the engraving grid; row 0 is the TOP of the image (as stored).
pub fn burn_bitmap(img: &image::DynamicImage, s: &RasterSettings) -> Result<(Vec<bool>, usize, usize), Error> {
    // Pixel count = ceil(size / fillInterval) with the SIZE held as float32 (6.3 mm is 6.3000002 there, which gives
    // 46 columns, not 45). Plain ceil, no epsilon; 5.6 mm (5.5999999 in f32) stays 40.
    let nx = ((s.width_mm as f32) as f64 / s.fill_interval).ceil().max(1.0) as usize;
    let ny = ((s.height_mm as f32) as f64 / s.fill_interval).ceil().max(1.0) as usize;
    let rgb = img.to_rgb8();
    let (sw, sh) = (rgb.width() as usize, rgb.height() as usize);
    // Grey conversion happens at SOURCE resolution, then the grey image is resampled. This only matters for Luster
    // ((max+min)/2 is not linear): resizing the channels first gave 89 wrong pixels of 1058 on a noise image.
    let src: Vec<f64> = rgb.pixels().map(|p| {
        let v = to_grey(p[0] as f64, p[1] as f64, p[2] as f64, s.grey);
        if s.invert { 255.0 - v } else { v }
    }).collect();
    let g = resize(&src, sw, sh, nx, ny);
    let burn = match s.mode {
        Mode::Bw => g.iter().map(|&v| v < s.bw_threshold).collect(),
        Mode::Greyscale => {
            let k = kernel(&s.algorithm).ok_or_else(|| Error::Image(format!("unknown algorithm {}", s.algorithm)))?;
            dither(&g, nx, ny, &k)
        }
        Mode::Halftone(cell) => halftone(&g, nx, ny, cell.max(2) as f64),
    };
    Ok((burn, nx, ny))
}

fn r3(v: f64) -> f64 { (v * 1000.0).round() / 1000.0 }

pub fn raster_toolpath(img: &image::DynamicImage, s: &RasterSettings) -> Result<Value, Error> {
    let (burn, nx, ny) = burn_bitmap(img, s)?;
    let p = s.fill_interval;
    let power = (s.power_percent.clamp(0.0, 100.0) / 100.0 * 255.0).floor();
    let xe = |k: usize| -(nx as f64) * p / 2.0 + k as f64 * p;
    let mut data: Vec<Value> = vec![
        json!({"C": "; G-code for laser engraving"}), json!({"C": "; Generated by luban-toolpath-poc"}), json!({"C": "; G-code START <<<"}),
        json!({"G": 90}), json!({"G": 21}),
        json!({"M": 2000, "W": 1.0, "P": 100.0}), json!({"M": 2000, "W": 2.0, "P": 100.0}),
        json!({"M": 4, "S": 0.0}), json!({"M": 9}), json!({"M": 2000, "L": 23.0, "P": 1.0}),
        json!({"G": 0, "F": s.jog_speed}), json!({"G": 1, "F": s.work_speed}),
    ];
    let (mut min, mut max) = ((0.0f64, 0.0f64), (0.0f64, 0.0f64));
    let mut pos = (0.0f64, 0.0f64);
    let (mut cut, mut jog, mut rows_done) = (0.0f64, 0.0f64, 0usize);
    let upd = |x: f64, y: f64, min: &mut (f64, f64), max: &mut (f64, f64)| { *min = (min.0.min(x), min.1.min(y)); *max = (max.0.max(x), max.1.max(y)); };
    for j in 0..ny {
        let row = &burn[(ny - 1 - j) * nx..(ny - j) * nx]; // grid row 0 is the bottom
        let (first, last) = match (row.iter().position(|&b| b), row.iter().rposition(|&b| b)) { (Some(a), Some(b)) => (a, b), _ => continue };
        let y = -((ny as f64) - 1.0) / 2.0 * p + j as f64 * p;
        let rev = j % 2 == 1;
        let start_x = if rev { xe(last + 1) } else { xe(first) };
        let mut cmd = Map::new();
        cmd.insert("G".into(), json!(1));
        if start_x != pos.0 || rows_done == 0 { cmd.insert("X".into(), json!(r3(start_x))); }
        if y != pos.1 || rows_done == 0 { cmd.insert("Y".into(), json!(r3(y))); }
        if rows_done > 0 { cmd.insert("S".into(), json!(0.0)); }
        jog += ((start_x - pos.0).powi(2) + (y - pos.1).powi(2)).sqrt();
        data.push(Value::Object(cmd));
        pos = (start_x, y);
        upd(start_x, y, &mut min, &mut max);
        // runs in travel order
        let idx: Vec<usize> = if rev { (first..=last).rev().collect() } else { (first..=last).collect() };
        let mut i = 0;
        while i < idx.len() {
            let b = row[idx[i]]; let mut k = i;
            while k + 1 < idx.len() && row[idx[k + 1]] == b { k += 1; }
            let end_x = if rev { xe(idx[k]) } else { xe(idx[k] + 1) };
            data.push(json!({"G": 1, "X": r3(end_x), "S": if b { power } else { 0.0 }}));
            cut += (end_x - pos.0).abs(); pos.0 = end_x; upd(end_x, y, &mut min, &mut max);
            i = k + 1;
        }
        rows_done += 1;
    }
    if rows_done > 0 { jog += (pos.0.powi(2) + pos.1.powi(2)).sqrt(); }
    data.push(json!({"G": 0, "X": 0.0, "Y": 0.0}));
    data.push(json!({"M": 5, "S": 0.0}));
    data.push(json!({"C": "; G-code END <<<"}));
    let est = if rows_done == 0 { 0.0 } else { cut / (s.work_speed / 60.0) + jog / (s.jog_speed / 60.0) };
    Ok(json!({
        "from": "luban-toolpath-poc", "headType": "laser", "mode": match s.mode { Mode::Bw => "bw", Mode::Greyscale | Mode::Halftone(_) => "greyscale" },
        "movementMode": "greyscale-line", "estimatedTime": r3(est),
        "boundingBox": {"min": {"x": min.0, "y": min.1, "z": 0, "b": 0}, "max": {"x": max.0, "y": max.1, "z": 0, "b": 0}},
        "data": data
    }))
}
