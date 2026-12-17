use luban_toolpath_poc::{laser_vector_toolpath, LaserVectorSettings};

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.len() < 4 {
        eprintln!("usage: luban-toolpath-poc <file.svg> <width_mm> <height_mm> [work_speed] [jog_speed] [power_percent]");
        std::process::exit(2);
    }
    let svg = std::fs::read_to_string(&args[1]).unwrap_or_else(|e| { eprintln!("{}: {e}", args[1]); std::process::exit(1) });
    let num = |i: usize, d: f64| args.get(i).map(|v| v.parse().expect("number")).unwrap_or(d);
    let s = LaserVectorSettings {
        width_mm: num(2, 0.0), height_mm: num(3, 0.0),
        work_speed: num(4, 800.0), jog_speed: num(5, 3000.0), fixed_power_percent: num(6, 100.0),
        ..Default::default()
    };
    match laser_vector_toolpath(&svg, &s) {
        Ok(v) => println!("{}", serde_json::to_string_pretty(&v).unwrap()),
        Err(e) => { eprintln!("{e}"); std::process::exit(1) }
    }
}
