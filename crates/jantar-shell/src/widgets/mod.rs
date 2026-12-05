//! Built-in panel widgets and the registry that creates them from `panel.widgets`.

mod basic;
mod clock;

use jantar_config::Config;
use jantar_ui::Widget;

/// Create the widgets listed in `panel.widgets`, in order. Unknown names were already
/// reported as config warnings; names planned for later stages are skipped quietly.
pub fn build(config: &Config) -> Vec<Box<dyn Widget>> {
    let mut out: Vec<Box<dyn Widget>> = Vec::new();
    for name in &config.panel.widgets {
        match name.as_str() {
            "spacer" => out.push(Box::new(basic::Spacer)),
            "launcher" => out.push(Box::<basic::Launcher>::default()),
            "clock" => out.push(Box::new(clock::Clock::new(&config.panel.widget.clock))),
            "pinned" | "tasklist" | "network" => {
                log::debug!("widget \"{name}\" not implemented yet");
            }
            _ => {}
        }
    }
    out
}
