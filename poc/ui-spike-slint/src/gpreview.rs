//! Reads the finished G-code text (not the toolpath it came from) and says what a machine would do with it: where it
//! moves, how deep, what it burns or cuts, and what looks wrong. It is an independent check on the file that is about to
//! be saved or uploaded, so it knows only the few G and M words our files use and flags every other one.
type Pt = (f64, f64);
pub type Seg = (Pt, Pt);

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Kind { Laser, Cnc }

#[derive(Debug, Default)]
pub struct Preview {
    /// Cutting or burning moves, and moves without cutting (rapids, laser off, above the material).
    pub cuts: Vec<Seg>, pub travel: Vec<Seg>,
    pub lines: usize, pub moves: usize,
    pub min: Pt, pub max: Pt, pub min_z: f64, pub max_z: f64,
    pub cut_length: f64,
    pub warnings: Vec<String>,
}

/// `max_depth`: for CNC the deepest cut the form allows (positive mm); `bed`: the work area.
pub fn parse(text: &str, kind: Kind, max_depth: f64, bed: Pt) -> Preview {
    let mut p = Preview { min: (f64::MAX, f64::MAX), max: (f64::MIN, f64::MIN), min_z: 0.0, max_z: 0.0, ..Default::default() };
    let (mut x, mut y, mut z) = (0.0f64, 0.0f64, 0.0f64);
    let (mut relative, mut spindle, mut power, mut ever_on, mut cut_seen_off) = (false, false, 0.0f64, false, false);
    let mut unknown: std::collections::BTreeMap<String, usize> = Default::default();
    let mut air_rapid = false;
    let mut cut_without_spindle = false;
    let mut moved = false;
    p.min_z = 0.0;
    for raw in text.lines() {
        p.lines += 1;
        let line = raw.split(';').next().unwrap_or("").trim();
        if line.is_empty() { continue; }
        let words: Vec<(char, f64)> = line.split_whitespace().filter_map(|w| { let c = w.chars().next()?.to_ascii_uppercase(); w[1..].parse::<f64>().ok().map(|v| (c, v)) }).collect();
        let Some(&(c0, n0)) = words.first() else { continue };
        let get = |k: char| words.iter().find(|w| w.0 == k).map(|w| w.1);
        match (c0, n0 as i64) {
            ('G', 0) | ('G', 1) => {
                let rapid = n0 as i64 == 0;
                let (nx, ny, nz) = if relative { (x + get('X').unwrap_or(0.0), y + get('Y').unwrap_or(0.0), z + get('Z').unwrap_or(0.0)) } else { (get('X').unwrap_or(x), get('Y').unwrap_or(y), get('Z').unwrap_or(z)) };
                if let Some(s) = get('S') { power = s; }
                let xy = nx != x || ny != y;
                if xy {
                    let burning = match kind { Kind::Laser => !rapid && power > 0.0, Kind::Cnc => !rapid && nz < -1e-9 && z < -1e-9 };
                    if kind == Kind::Cnc && rapid && z < -1e-9 { air_rapid = true; }
                    if kind == Kind::Cnc && burning && !spindle { cut_without_spindle = true; }
                    if kind == Kind::Laser && burning { ever_on = true; }
                    let seg = ((x, y), (nx, ny));
                    if burning { p.cuts.push(seg); p.cut_length += ((nx - x).powi(2) + (ny - y).powi(2)).sqrt(); } else { p.travel.push(seg); if kind == Kind::Cnc && !rapid { cut_seen_off = true; } }
                }
                for q in [(x, y), (nx, ny)] { p.min = (p.min.0.min(q.0), p.min.1.min(q.1)); p.max = (p.max.0.max(q.0), p.max.1.max(q.1)); }
                p.min_z = p.min_z.min(nz); p.max_z = p.max_z.max(nz);
                if xy || nz != z { p.moves += 1; moved = true; }
                x = nx; y = ny; z = nz;
            }
            ('G', 90) => relative = false,
            ('G', 91) => relative = true,
            ('G', 21) | ('G', 4) => {}
            ('M', 3) | ('M', 4) => { if let Some(s) = get('S') { power = s; } spindle = kind == Kind::Cnc || spindle; if kind == Kind::Cnc && get('P').map_or(true, |v| v > 0.0) { spindle = true; } }
            ('M', 5) => { spindle = false; power = 0.0; }
            ('M', 9) | ('M', 2000) => {}
            (c, n) => { *unknown.entry(format!("{c}{n}")).or_default() += 1; }
        }
    }
    if !moved { p.min = (0.0, 0.0); p.max = (0.0, 0.0); }
    for (k, n) in &unknown {
        p.warnings.push(if k == "G2" || k == "G3" { format!("{k} ({n}×): Bögen werden hier nicht dargestellt") } else { format!("Unbekannter Befehl {k} ({n}×): wird nicht dargestellt") });
    }
    let (w, h) = (p.max.0 - p.min.0, p.max.1 - p.min.1);
    if moved && (w > bed.0 + 1e-6 || h > bed.1 + 1e-6) { p.warnings.push(format!("Die Bewegungen sind {w:.0} × {h:.0} mm groß, die Arbeitsfläche {:.0} × {:.0} mm", bed.0, bed.1)); }
    if kind == Kind::Cnc {
        if air_rapid { p.warnings.push("Eilgang (G0) in X/Y, während das Werkzeug im Material steckt (Z unter 0)".into()); }
        if cut_without_spindle { p.warnings.push("Fräsbewegung, bevor die Spindel eingeschaltet wurde (M3)".into()); }
        if p.min_z < -max_depth - 1e-6 { p.warnings.push(format!("Tiefster Punkt Z {:.2} mm ist tiefer als die Frästiefe {max_depth:.2} mm", p.min_z)); }
        if spindle { p.warnings.push("Die Spindel läuft am Dateiende noch (kein M5)".into()); }
        if p.cuts.is_empty() && moved { p.warnings.push("Keine Fräsbewegung in der Datei".into()); }
    } else {
        if power > 0.0 { p.warnings.push("Der Laser ist am Dateiende noch an (Leistung nicht 0)".into()); }
        if moved && !ever_on { p.warnings.push("Der Laser brennt in der Datei nirgends".into()); }
    }
    let _ = cut_seen_off;
    p
}

/// One line of facts for the panel.
pub fn stats(v: &Preview, kind: Kind) -> String {
    let mut t = format!("{} Zeilen, {} Bewegungen\nBrennen/Fräsen: {:.0} mm Weg, {} Strecken\nBereich X {:.1} … {:.1}, Y {:.1} … {:.1} mm", v.lines, v.moves, v.cut_length, v.cuts.len(), v.min.0, v.max.0, v.min.1, v.max.1);
    if kind == Kind::Cnc { t += &format!("\nZ {:.2} … {:.2} mm", v.min_z, v.max_z); }
    t
}

/// The text for the read-only view: all of it when short, else the first 600 and last 100 lines.
pub fn excerpt(text: &str) -> String {
    let lines: Vec<&str> = text.lines().collect();
    if lines.len() <= 700 { return text.to_string(); }
    let mut o = lines[..600].join("\n");
    o += &format!("\n\n… {} Zeilen ausgelassen …\n\n", lines.len() - 700);
    o += &lines[lines.len() - 100..].join("\n");
    o
}

#[cfg(test)]
mod tests {
    use super::*;
    const BED: Pt = (320.0, 350.0);
    #[test]
    fn long_files_are_cut_down_for_the_text_view() {
        let t: String = (0..2000).map(|i| format!("G1 X{i}\n")).collect();
        let e = excerpt(&t);
        assert!(e.contains("1300 Zeilen ausgelassen") && e.contains("X1999") && e.contains("X599") && !e.contains("X600\n"));
        assert_eq!(excerpt("G1 X1\n"), "G1 X1\n");
    }
    #[test]
    fn a_cnc_square_two_passes() {
        let g = "G90\nG21\nM3 P50\nG0 Z5\nG0 X0 Y0\nG1 Z-1 F100\nG1 X10 F300\nG1 Y10\nG1 X0\nG1 Y0\nG0 Z5\nG1 Z-2\nG1 X10\nG0 Z5 ; up\nM5\n";
        let v = parse(g, Kind::Cnc, 2.0, BED);
        assert!(v.warnings.is_empty(), "{:?}", v.warnings);
        assert_eq!(v.cuts.len(), 5);
        assert!((v.cut_length - 50.0).abs() < 1e-9, "{}", v.cut_length);
        assert_eq!((v.min, v.max, v.min_z, v.max_z), ((0.0, 0.0), (10.0, 10.0), -2.0, 5.0));
    }
    #[test]
    fn what_looks_wrong_is_flagged() {
        // rapid sideways inside the material, no spindle, too deep, arc, left running
        let g = "G90\nG0 Z5\nG0 X0 Y0\nG1 Z-3\nG1 X10\nG0 X20\nG2 X30 Y0 I5 J0\nG28\n";
        let w = parse(g, Kind::Cnc, 2.0, BED).warnings.join(" | ");
        for want in ["Eilgang", "Spindel eingeschaltet", "tiefer als die Frästiefe", "G2", "G28"] { assert!(w.contains(want), "{want}: {w}"); }
        let big = parse("G90\nG0 X0 Y0\nG1 X400 Y10 S100\n", Kind::Laser, 0.0, BED).warnings.join(" | ");
        assert!(big.contains("Arbeitsfläche") && big.contains("noch an"), "{big}");
    }
    #[test]
    fn relative_z_and_the_laser_on_off_logic() {
        let g = "G90\nM4 S0\nG0 X0 Y0\nG1 X10 S153\nG1 Y10\nG1 Y20 S0\nG91\nG0 Z-0.5 F150\nG90\nG1 X0 S255\nM5\n";
        let v = parse(g, Kind::Laser, 0.0, BED);
        assert!(v.warnings.is_empty(), "{:?}", v.warnings);
        assert_eq!(v.cuts.len(), 3, "two burning moves, then a dark move (S0) is travel, then burning again");
        assert_eq!(v.travel.len(), 1);
        assert!((v.min_z + 0.5).abs() < 1e-9, "relative Z move counted: {}", v.min_z);
    }
    #[test]
    fn our_own_files_pass_clean() {
        // CNC file from the real pipeline
        let svg = "<svg xmlns='http://www.w3.org/2000/svg' width='80mm' height='60mm' viewBox='0 0 80 60'><rect x='10' y='10' width='60' height='40' fill='none' stroke='black'/></svg>";
        for (pt, tabs) in [(luban_toolpath_poc::cnc::PathType::Outline, 0usize), (luban_toolpath_poc::cnc::PathType::Pocket, 0), (luban_toolpath_poc::cnc::PathType::Outline, 3)] {
            let s = luban_toolpath_poc::cnc::CncPathSettings { width_mm: 80.0, height_mm: 60.0, target_depth: 3.0, step_down: 1.0, path_type: pt, tool_diameter: 3.0, step_over: 2.0,
                tabs: luban_toolpath_poc::cnc::Tabs { count: tabs, ..Default::default() }, ..Default::default() };
            let tp = luban_toolpath_poc::cnc::cnc_path_toolpath(svg, &s).unwrap();
            let text = crate::cncjob::gcode(&tp, &s, "t");
            let v = parse(&text, Kind::Cnc, 3.0, BED);
            assert!(v.warnings.is_empty(), "{pt:?} tabs {tabs}: {:?}", v.warnings);
            assert!(!v.cuts.is_empty() && v.min_z <= -2.99);
        }
        // laser file from the real pipeline
        let ps = crate::laser::validate(&crate::laser::LForm { mode: crate::laser::LINE, img_mode: 0, invert: 0, v: ["60", "800", "2", "0.5", "0.1", "128", "40", "0", "0", "0", "1", "40", "600", "1", "20", "400", "2"].map(String::from), layers_used: [true, false, false] }).unwrap();
        let plan = crate::laser::plan_vector(svg, (80.0, 60.0), &ps).unwrap();
        let text = crate::laser::gcode(&plan, &ps, "t");
        let v = parse(&text, Kind::Laser, 0.0, BED);
        assert!(v.warnings.is_empty(), "{:?}", v.warnings);
        assert!(!v.cuts.is_empty() && v.min_z < 0.0, "the focus drop of pass two shows: {}", v.min_z);
    }
}
