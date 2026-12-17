//! The Snapmaker 2.0 series (A150/A250/A350) is reached over plain HTTP on port 8080, as Luban's `SstpHttpChannel` does:
//! `POST /api/v1/connect` (form body `token=...`; the first time the touchscreen asks the person to confirm),
//! `GET /api/v1/status?token=...`, `POST /api/v1/upload` (multipart: `token`, `file`), `POST /api/v1/disconnect`.
//! (SACP on port 8888 is what the newer Artisan, J1 and Ray use, not the A350.)
//!
//! This crate deliberately has NO start, pause or stop. Sending a file puts it on the machine; starting it is done at the
//! machine's touchscreen, where the person can see the work area. Everything here was written from reading Luban's code
//! and tested against a mock server written from the same reading: it has not talked to a real machine yet.

use serde_json::Value;
use std::time::Duration;

pub const PORT: u16 = 8080;

#[derive(Debug, PartialEq)]
pub enum Connect {
    /// Connected; `token` is to be sent with every later request (keep it: it saves the touchscreen confirmation next time).
    Connected { token: String, info: Value },
    /// The machine waits for the person to confirm on its touchscreen; ask again with the same token.
    WaitingForTouchscreen { token: Option<String> },
    /// The machine said no (wrong token, someone else connected, busy).
    Refused(String),
}

fn agent() -> ureq::Agent {
    ureq::Agent::config_builder()
        .http_status_as_error(false)
        .timeout_global(Some(Duration::from_secs(5)))
        .build()
        .into()
}

fn base(host: &str) -> String {
    let h = host.trim().trim_end_matches('/');
    let h = h.strip_prefix("http://").unwrap_or(h);
    if h.contains(':') { format!("http://{h}") } else { format!("http://{h}:{PORT}") }
}

fn form_escape(s: &str) -> String {
    s.bytes().map(|b| if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect()
}

pub fn connect(host: &str, token: Option<&str>) -> Result<Connect, String> {
    let url = format!("{}/api/v1/connect", base(host));
    let body = token.filter(|t| !t.is_empty()).map(|t| format!("token={}", form_escape(t))).unwrap_or_default();
    let mut res = agent().post(&url).header("Content-Type", "application/x-www-form-urlencoded").send(body.as_bytes()).map_err(|e| format!("Keine Verbindung zu {host}: {e}"))?;
    let code = res.status().as_u16();
    let text = res.body_mut().read_to_string().unwrap_or_default();
    let json: Option<Value> = serde_json::from_str(&text).ok();
    let tok = json.as_ref().and_then(|j| j["token"].as_str()).map(String::from);
    // Luban reads a body `code` of 202 or 203 as "waiting for confirmation on the machine"
    let body_code = json.as_ref().and_then(|j| j["code"].as_i64());
    if code == 202 || code == 203 || body_code == Some(202) || body_code == Some(203) { return Ok(Connect::WaitingForTouchscreen { token: tok.or_else(|| token.map(String::from)) }); }
    if code == 200 {
        if let (Some(token), Some(info)) = (tok, json) { return Ok(Connect::Connected { token, info }); }
        return Ok(Connect::Refused("Die Maschine hat ohne Token geantwortet".into()));
    }
    Ok(Connect::Refused(format!("HTTP {code}: {}", text.chars().take(200).collect::<String>())))
}

/// The machine's status (position, temperatures, job state; the exact fields depend on the firmware).
pub fn status(host: &str, token: &str) -> Result<Value, String> {
    let url = format!("{}/api/v1/status?token={}", base(host), form_escape(token));
    let mut res = agent().get(&url).call().map_err(|e| format!("Keine Verbindung zu {host}: {e}"))?;
    let code = res.status().as_u16();
    let text = res.body_mut().read_to_string().map_err(|e| e.to_string())?;
    if code != 200 { return Err(format!("HTTP {code}: {}", text.chars().take(200).collect::<String>())); }
    serde_json::from_str(&text).map_err(|_| "Keine gültige Antwort (kein JSON)".to_string())
}

/// Put a G-code file on the machine. Does not start it.
pub fn upload(host: &str, token: &str, file_name: &str, data: &[u8]) -> Result<(), String> {
    if file_name.is_empty() || file_name.contains(['"', '\r', '\n', '/', '\\']) { return Err("Ungültiger Dateiname".into()); }
    let boundary = "----rustmaker7d1c0a9e4b2f";
    let mut body: Vec<u8> = vec![];
    body.extend(format!("--{boundary}\r\nContent-Disposition: form-data; name=\"token\"\r\n\r\n{token}\r\n").as_bytes());
    body.extend(format!("--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"{file_name}\"\r\nContent-Type: application/octet-stream\r\n\r\n").as_bytes());
    body.extend(data);
    body.extend(format!("\r\n--{boundary}--\r\n").as_bytes());
    let url = format!("{}/api/v1/upload", base(host));
    let a: ureq::Agent = ureq::Agent::config_builder().http_status_as_error(false).timeout_global(Some(Duration::from_secs(300))).build().into();
    let res = a.post(&url).header("Content-Type", format!("multipart/form-data; boundary={boundary}")).send(&body[..]).map_err(|e| format!("Keine Verbindung zu {host}: {e}"))?;
    let code = res.status().as_u16();
    if code == 200 { Ok(()) } else { Err(format!("Die Maschine hat die Datei nicht angenommen (HTTP {code})")) }
}

pub fn disconnect(host: &str, token: &str) -> Result<(), String> {
    let url = format!("{}/api/v1/disconnect", base(host));
    agent().post(&url).header("Content-Type", "application/x-www-form-urlencoded").send(format!("token={}", form_escape(token)).as_bytes()).map(|_| ()).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests;
