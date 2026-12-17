//! `machine-probe HOST [TOKEN]`: connect, print what the machine says, read its status, disconnect. Starts nothing, moves nothing.
use machine_link::*;
fn main() {
    let mut a = std::env::args().skip(1);
    let Some(host) = a.next() else { eprintln!("usage: machine-probe HOST [TOKEN]   (HOST is the machine's IP address)"); std::process::exit(2) };
    let mut token = a.next();
    for round in 0..20 {
        match connect(&host, token.as_deref()) {
            Ok(Connect::Connected { token: t, info }) => {
                println!("connected. keep this token for next time: {t}\nconnect reply: {info}");
                match status(&host, &t) { Ok(s) => println!("status: {s}"), Err(e) => println!("status failed: {e}") }
                let _ = disconnect(&host, &t);
                return;
            }
            Ok(Connect::WaitingForTouchscreen { token: t }) => { if round == 0 { println!("confirm the connection on the machine's touchscreen (waiting up to 60 s) ..."); } token = t; std::thread::sleep(std::time::Duration::from_secs(3)); }
            Ok(Connect::Refused(m)) => { println!("refused: {m}"); std::process::exit(1) }
            Err(e) => { println!("{e}"); std::process::exit(1) }
        }
    }
    println!("nobody confirmed on the touchscreen in time");
    std::process::exit(1);
}
