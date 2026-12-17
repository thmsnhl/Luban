//! The machine panel's logic that needs no window: what the machine's reply means for our job, file names for the
//! upload, and the remembered address and token.
use serde_json::Value;

pub const LASER_10W: i64 = 4;
pub const CNC_STANDARD: i64 = 2;

/// Name of the tool head in the connect reply (`headType`), as Luban's `SstpHttpChannel` reads it.
pub fn head_name(head_type: i64) -> &'static str {
    match head_type {
        1 => "3D-Druckkopf (1 Düse)", 2 => "CNC-Fräse (Standard)", 3 => "Laser 1,6 W", 4 => "Laser 10 W", 5 => "3D-Druckkopf (2 Düsen)",
        6 => "Laser 20 W", 7 => "Laser 40 W", 8 => "CNC-Fräse 200 W", 9 => "Laser 2 W", _ => "unbekannter Kopf",
    }
}

/// What the machine says about itself, and whether it fits the job: `want` is the head type the job is made for
/// ([`LASER_10W`] or [`CNC_STANDARD`]). Returns (text for the panel, reason to refuse an upload).
pub fn describe(info: &Value, want: i64) -> (String, Option<String>) {
    let series = info["series"].as_str().unwrap_or("Snapmaker");
    let Some(h) = info["headType"].as_i64() else { return (format!("{series} · Werkzeugkopf unbekannt"), None) };
    let text = format!("{series} · {}", head_name(h));
    let refuse = (h != want).then(|| format!("Die Maschine meldet „{}“, der Job ist für „{}“. Bitte den Kopf prüfen.", head_name(h), head_name(want)));
    (text, refuse)
}

/// A file name the machine's touchscreen can show: letters, digits, dash and underscore, then the extension (`nc` laser, `cnc` CNC).
pub fn upload_name(doc_name: &str, ext: &str) -> String {
    let stem = std::path::Path::new(doc_name).file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    let clean: String = stem.chars().map(|c| match c { 'ä' => 'a', 'ö' => 'o', 'ü' => 'u', 'Ä' => 'A', 'Ö' => 'O', 'Ü' => 'U', c if c.is_ascii_alphanumeric() || c == '-' || c == '_' => c, _ => '_' }).collect();
    let clean = clean.trim_matches('_');
    format!("{}.{ext}", if clean.is_empty() { "rustmaker" } else { &clean[..clean.len().min(40)] })
}

/// Short status line from the machine's status JSON; unknown fields are simply left out.
pub fn status_line(s: &Value) -> String {
    let mut parts = vec![];
    if let Some(v) = s["status"].as_str() { parts.push(format!("Status {v}")); }
    let f = |k: &str| s[k].as_f64();
    if let (Some(x), Some(y)) = (f("x"), f("y")) { parts.push(format!("X {x:.1} Y {y:.1}")); }
    if let Some(z) = f("z") { parts.push(format!("Z {z:.1}")); }
    if parts.is_empty() { s.to_string().chars().take(160).collect() } else { parts.join(" · ") }
}

/// Where the address and the token are kept between runs: the user's home folder, readable by the user only.
pub fn config_path() -> Option<std::path::PathBuf> {
    std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")).map(|h| std::path::PathBuf::from(h).join(".rustmaker-machine.json"))
}
pub fn load(path: &std::path::Path) -> (String, Option<String>) {
    let v: Value = std::fs::read_to_string(path).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or(Value::Null);
    (v["host"].as_str().unwrap_or("").to_string(), v["token"].as_str().map(String::from))
}
pub fn save(path: &std::path::Path, host: &str, token: Option<&str>) -> std::io::Result<()> {
    let text = serde_json::json!({"host": host, "token": token}).to_string();
    #[cfg(unix)]
    { use std::io::Write; use std::os::unix::fs::OpenOptionsExt;
      let mut f = std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(path)?; f.write_all(text.as_bytes()) }
    #[cfg(not(unix))]
    { std::fs::write(path, text) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn only_the_10_watt_laser_head_passes_for_our_job() {
        let (t, r) = describe(&json!({"series": "Snapmaker 2.0 A350", "headType": 4}), LASER_10W);
        assert!(t.contains("A350") && t.contains("10 W") && r.is_none(), "{t}");
        for h in [1, 2, 3, 5, 6, 7, 8, 9, 42] { assert!(describe(&json!({"headType": h}), LASER_10W).1.is_some(), "{h}"); }
        assert!(describe(&json!({"headType": 2}), CNC_STANDARD).1.is_none() && describe(&json!({"headType": 4}), CNC_STANDARD).1.is_some());
        let (t, r) = describe(&json!({"series": "X"}), LASER_10W);
        assert!(t.contains("unbekannt") && r.is_none(), "no head type: say so, do not refuse");
    }
    #[test]
    fn upload_names_are_plain() {
        assert_eq!(upload_name("Drachen Müller (1).svg", "nc"), "Drachen_Muller__1.nc");
        assert_eq!(upload_name("../../x.svg", "cnc"), "x.cnc");
        assert_eq!(upload_name("日本語.svg", "nc"), "rustmaker.nc");
        assert_eq!(upload_name("a".repeat(100).as_str(), "nc").len(), 43);
        assert!(!upload_name("a b\"c.svg", "nc").contains(['"', ' ', '/']));
    }
    #[test]
    fn the_status_line_names_what_it_knows() {
        assert_eq!(status_line(&json!({"status": "IDLE", "x": 1.0, "y": 2.55, "z": 0})), "Status IDLE · X 1.0 Y 2.5 · Z 0.0");
        assert!(status_line(&json!({"foo": 1})).contains("foo"));
    }
    #[test]
    fn the_address_and_token_are_remembered_privately() {
        let dir = std::env::temp_dir().join(format!("rustmaker-link-test-{}", std::process::id())); std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("m.json");
        assert_eq!(load(&p), ("".to_string(), None));
        save(&p, "192.168.1.20", Some("tok")).unwrap();
        assert_eq!(load(&p), ("192.168.1.20".to_string(), Some("tok".to_string())));
        #[cfg(unix)] { use std::os::unix::fs::PermissionsExt; assert_eq!(std::fs::metadata(&p).unwrap().permissions().mode() & 0o777, 0o600); }
        std::fs::remove_dir_all(dir).unwrap();
    }
}
