//! Built-in panel widgets and the registry that creates them from `panel.widgets`.

mod basic;
mod clock;
mod pinned;

pub use pinned::PinnedApp;

use jantar_config::Config;
use jantar_ui::Widget;

/// Create the widgets listed in `panel.widgets`, in order. Unknown names were already
/// reported as config warnings; names planned for later stages are skipped quietly.
/// `pinned` are the pinned programs that are installed, in the configured order.
pub fn build(config: &Config, pinned: &[PinnedApp]) -> Vec<Box<dyn Widget>> {
    let mut out: Vec<Box<dyn Widget>> = Vec::new();
    for name in &config.panel.widgets {
        match name.as_str() {
            "spacer" => out.push(Box::new(basic::Spacer)),
            "launcher" => out.push(Box::<basic::Launcher>::default()),
            "clock" => out.push(Box::new(clock::Clock::new(&config.panel.widget.clock))),
            "pinned" => out.push(Box::new(pinned::Pinned::new(pinned.to_vec()))),
            "tasklist" | "network" => {
                log::debug!("widget \"{name}\" not implemented yet");
            }
            _ => {}
        }
    }
    out
}
