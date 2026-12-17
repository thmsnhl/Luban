//! CNC G-code for the Snapmaker 2.0 A350 with the standard CNC module (Marlin flavour), through the same G-code text
//! stage that was checked byte for byte against Luban's JavaScript on 54 CNC jobs. The feeds are the defaults of the
//! toolpath code: the app does not offer them as fields yet.
use luban_toolpath_poc::cnc::CncPathSettings;
use luban_toolpath_poc::gcode::{build_gcode, Job};
use serde_json::{json, Value};

pub const BED: (f64, f64) = (320.0, 350.0);

/// Width and height the tool path covers, in mm (the path of the tool centre, not the cut edge).
pub fn extent(tp: &Value) -> (f64, f64) {
    let b = |m: &str, a: &str| tp["boundingBox"][m][a].as_f64().unwrap_or(0.0);
    (b("max", "x") - b("min", "x"), b("max", "y") - b("min", "y"))
}

pub fn too_big(tp: &Value) -> Option<String> {
    let (w, h) = extent(tp);
    (w > BED.0 + 1e-6 || h > BED.1 + 1e-6).then(|| format!("Der Weg ist {w:.0} × {h:.0} mm groß, die Arbeitsfläche {:.0} × {:.0} mm. Kleiner skalieren, dann G-Code speichern.", BED.0, BED.1))
}

/// The file text. X and Y are measured from the middle of the document (set the work origin of the machine there),
/// Z zero is the top of the material.
pub fn gcode(tp: &Value, s: &CncPathSettings, note: &str) -> String {
    let cfg = json!({"jogSpeed": s.jog_speed, "workSpeed": s.work_speed, "plungeSpeed": s.plunge_speed, "dwellTime": 5, "stopHeight": s.stop_height, "safetyHeight": s.safety_height});
    let job = Job { head_type: "cnc".into(), tool_head: "standardCNCToolheadForSM2".into(), series: "Snapmaker 2.0 A350".into(), grbl: false, work_size: BED,
        origin: "center".into(), thumbnail: None,
        trailer: vec![format!(";{note}"), ";NOT VERIFIED ON A MACHINE: first run on scrap, supervised, spindle guard and eye protection, Z zero on the material top".into(), "".into()] };
    build_gcode(tp, cfg.as_object().unwrap(), &job)
}

/// A line for the panel: what the file will do that is not obvious from the form.
pub fn summary(s: &CncPathSettings) -> String {
    format!("Vorschub {} mm/min, Eintauchen {} mm/min, Eilgang {} mm/min, Spindel 100 %, Zustellung {} mm je Durchgang, Sicherheitshöhe {} mm. Z-Null = Oberseite des Materials, X/Y-Null = Mitte des Dokuments.",
        s.work_speed, s.plunge_speed, s.jog_speed, s.step_down, s.stop_height)
}

#[cfg(test)]
mod tests {
    use super::*;
    use luban_toolpath_poc::cnc::{cnc_path_toolpath, PathType};
    fn job(w: f64, h: f64) -> (Value, CncPathSettings) {
        let svg = format!("<svg xmlns='http://www.w3.org/2000/svg' width='{0}mm' height='{1}mm' viewBox='0 0 {0} {1}'><rect x='10' y='10' width='{2}' height='{3}' fill='none' stroke='black'/></svg>", w, h, w - 20.0, h - 20.0);
        let s = CncPathSettings { width_mm: w, height_mm: h, target_depth: 2.0, step_down: 1.0, path_type: PathType::Outline, tool_diameter: 3.175, ..Default::default() };
        (cnc_path_toolpath(&svg, &s).unwrap(), s)
    }
    #[test]
    fn the_file_has_the_cnc_header_the_cut_depth_and_the_safety_lines() {
        let (tp, s) = job(60.0, 40.0);
        let g = gcode(&tp, &s, "t");
        for want in [";header_type: cnc", ";tool_head: standardCNCToolheadForSM2", ";machine: Snapmaker 2.0 A350", ";gcode_flavor: marlin", ";origin: center", ";work_size_x: 320", "NOT VERIFIED", "M3 P100", "M5"] {
            assert!(g.contains(want), "{want}\n{g}");
        }
        assert!(g.contains("Z-2.00") || g.contains("Z-2"), "the full depth is cut:\n{g}");
        assert!(g.lines().any(|l| l.starts_with("G90")) && g.lines().any(|l| l.starts_with("G21")));
        // the spindle is off again at the end, after the last cut
        let ls: Vec<&str> = g.lines().collect();
        let last_m5 = ls.iter().rposition(|l| l.starts_with("M5")).unwrap();
        let last_cut = ls.iter().rposition(|l| l.starts_with("G1")).unwrap();
        assert!(last_m5 > last_cut);
        // no cut goes deeper than the target
        let deepest = g.lines().filter_map(|l| l.split_whitespace().find_map(|w| w.strip_prefix('Z')).and_then(|z| z.parse::<f64>().ok())).fold(0.0, f64::min);
        assert!((deepest + 2.0).abs() < 1e-9, "{deepest}");
    }
    #[test]
    fn a_job_larger_than_the_bed_is_refused() {
        let (tp, _) = job(60.0, 40.0);
        assert!(too_big(&tp).is_none());
        let (tp, _) = job(400.0, 100.0);
        assert!(too_big(&tp).unwrap().contains("Arbeitsfläche"));
    }
    #[test]
    fn the_summary_names_the_feeds_and_the_zero() {
        let t = summary(&CncPathSettings::default());
        assert!(t.contains("300 mm/min") && t.contains("Z-Null") && t.contains("100 %"), "{t}");
    }
}
