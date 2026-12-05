//! Try jantar-displays by hand or from a test script:
//!
//!   cargo run -p jantar-displays --example displays                    # list
//!   cargo run -p jantar-displays --example displays -- test DP-1 x=1920 y=0 scale=1.5
//!   cargo run -p jantar-displays --example displays -- apply DP-1 mode=1280x720 off=HDMI-A-1
//!
//! Options after the name: x=, y=, scale=, mode=WxH[@Hz], rotate=0|90|180|270, off (this
//! display) or off=NAME (another one), on.

use jantar_displays::{Displays, Setting, Transform};

fn main() {
    if let Err(e) = run() {
        eprintln!("displays: {e}");
        std::process::exit(1);
    }
}

fn run() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut displays = Displays::connect()?;
    let Some(command) = args.first() else {
        for d in displays.list() {
            let mode = d.current_mode.map_or("-".into(), |m| m.label());
            let size = d.logical_size().map_or("-".into(), |(w, h)| format!("{w}x{h}"));
            println!(
                "{} enabled={} mode={mode} position={},{} scale={} transform={:?} logical={size}",
                d.name, d.enabled, d.position.0, d.position.1, d.scale, d.transform
            );
            println!("  {} | {} | {} | {}", d.make, d.model, d.serial, d.description);
            let modes: Vec<String> = d.modes.iter().map(|m| m.label()).collect();
            println!("  modes: {}", modes.join(" "));
        }
        return Ok(());
    };
    let apply = match command.as_str() {
        "test" => false,
        "apply" => true,
        other => return Err(format!("unknown command {other}").into()),
    };
    let name = args.get(1).ok_or("missing display name")?;
    let list = displays.list();
    let current = list.iter().find(|d| &d.name == name).ok_or("no such display")?;
    let mut setting = Setting::current(current);
    let mut others = Vec::new();
    for opt in &args[2..] {
        let (key, value) = opt.split_once('=').unwrap_or((opt, ""));
        let pos = setting.position.unwrap_or_default();
        match key {
            "x" => setting.position = Some((value.parse()?, pos.1)),
            "y" => setting.position = Some((pos.0, value.parse()?)),
            "scale" => setting.scale = Some(value.parse()?),
            "off" if value.is_empty() => setting.enabled = false,
            "on" => setting.enabled = true,
            "off" => {
                let d = list.iter().find(|d| d.name == value).ok_or("no such display")?;
                others.push(Setting {
                    enabled: false,
                    ..Setting::current(d)
                });
            }
            "mode" => {
                let (size, hz) = value.split_once('@').unwrap_or((value, "0"));
                let (w, h) = size.split_once('x').ok_or("mode is WxH[@Hz]")?;
                setting.mode = Some((
                    w.parse()?,
                    h.parse()?,
                    (hz.parse::<f64>()? * 1000.0).round() as i32,
                ));
            }
            "rotate" => {
                setting.transform = Some(match value {
                    "0" => Transform::Normal,
                    "90" => Transform::_90,
                    "180" => Transform::_180,
                    "270" => Transform::_270,
                    _ => return Err("rotate is 0, 90, 180 or 270".into()),
                });
            }
            _ => return Err(format!("unknown option {opt}").into()),
        }
    }
    others.push(setting);
    let outcome = displays.configure(&others, apply)?;
    println!("{outcome:?}");
    Ok(())
}
