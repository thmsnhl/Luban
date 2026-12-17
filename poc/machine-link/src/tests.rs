use super::*;
use std::io::{Read, Write};
use std::net::TcpListener;

/// A mock machine on localhost that records each request (head + body) and answers with a canned reply.
fn mock(replies: Vec<(u16, &'static str)>) -> (String, std::thread::JoinHandle<Vec<String>>) {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = l.local_addr().unwrap().to_string();
    let h = std::thread::spawn(move || {
        let mut seen = vec![];
        for (code, body) in replies {
            let (mut s, _) = l.accept().unwrap();
            let mut buf = vec![]; let mut tmp = [0u8; 4096];
            loop {
                let n = s.read(&mut tmp).unwrap(); buf.extend(&tmp[..n]);
                if let Some(p) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                    let head = String::from_utf8_lossy(&buf[..p]).to_string();
                    let len = head.lines().find_map(|l| l.to_ascii_lowercase().strip_prefix("content-length:").map(|v| v.trim().parse::<usize>().unwrap())).unwrap_or(0);
                    while buf.len() < p + 4 + len { let n = s.read(&mut tmp).unwrap(); buf.extend(&tmp[..n]); }
                    seen.push(String::from_utf8_lossy(&buf).to_string());
                    break;
                }
            }
            let _ = write!(s, "HTTP/1.1 {code} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
        }
        seen
    });
    (addr, h)
}

#[test]
fn connecting_with_a_token_sends_it_as_a_form_and_returns_the_reply() {
    let (addr, h) = mock(vec![(200, r#"{"token":"abc123","series":"Snapmaker 2.0 A350","headType":3}"#)]);
    let r = connect(&addr, Some("old token")).unwrap();
    match r { Connect::Connected { token, info } => { assert_eq!(token, "abc123"); assert_eq!(info["headType"], 3); } o => panic!("{o:?}") }
    let req = &h.join().unwrap()[0];
    assert!(req.starts_with("POST /api/v1/connect "), "{req}");
    assert!(req.ends_with("token=old%20token"), "{req}");
}
#[test]
fn the_first_connection_waits_for_the_touchscreen() {
    let (addr, h) = mock(vec![(200, r#"{"code":202,"token":"t1"}"#), (202, "{}")]);
    assert_eq!(connect(&addr, None).unwrap(), Connect::WaitingForTouchscreen { token: Some("t1".into()) });
    assert_eq!(connect(&addr, Some("t1")).unwrap(), Connect::WaitingForTouchscreen { token: Some("t1".into()) });
    let seen = h.join().unwrap();
    assert!(seen[0].ends_with("\r\n\r\n"), "no token the first time: {}", seen[0]);
}
#[test]
fn a_refusal_and_a_dead_host_are_reported() {
    let (addr, _h) = mock(vec![(403, "no")]);
    assert!(matches!(connect(&addr, Some("x")).unwrap(), Connect::Refused(m) if m.contains("403")));
    let (addr, _h) = mock(vec![(200, "{}")]);
    assert!(matches!(connect(&addr, None).unwrap(), Connect::Refused(_)), "a 200 without a token is not a connection");
    assert!(connect("127.0.0.1:1", None).is_err());
}
#[test]
fn status_is_a_get_with_the_token_in_the_query() {
    let (addr, h) = mock(vec![(200, r#"{"status":"IDLE","x":1.5}"#), (500, "oops")]);
    assert_eq!(status(&addr, "a&b").unwrap()["status"], "IDLE");
    assert!(status(&addr, "t").is_err());
    let seen = h.join().unwrap();
    assert!(seen[0].starts_with("GET /api/v1/status?token=a%26b "), "{}", seen[0]);
}
#[test]
fn an_upload_is_multipart_with_token_and_file_and_names_are_checked() {
    let (addr, h) = mock(vec![(200, "{}"), (500, "")]);
    upload(&addr, "tok", "job.gcode", b"G90\nG0 X1\n").unwrap();
    assert!(upload(&addr, "tok", "job.gcode", b"x").is_err(), "a refused upload is an error");
    assert!(upload(&addr, "tok", "../evil.gcode", b"x").is_err());
    assert!(upload(&addr, "tok", "a\"b.gcode", b"x").is_err());
    let seen = h.join().unwrap();
    let r = &seen[0];
    assert!(r.starts_with("POST /api/v1/upload "), "{r}");
    assert!(r.contains("multipart/form-data; boundary=") && r.contains("name=\"token\"\r\n\r\ntok") && r.contains("name=\"file\"; filename=\"job.gcode\"") && r.contains("G90\nG0 X1\n"), "{r}");
}
#[test]
fn hosts_are_normalised() {
    assert_eq!(base("192.168.1.20"), "http://192.168.1.20:8080");
    assert_eq!(base(" http://10.0.0.5/ "), "http://10.0.0.5:8080");
    assert_eq!(base("localhost:9000"), "http://localhost:9000");
}
