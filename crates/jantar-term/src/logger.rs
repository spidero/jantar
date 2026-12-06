//! Minimal stderr logger (no extra dependencies). Level from `JANTAR_LOG`
//! (`error`, `warn`, `info`, `debug`, `trace`; default `info`). Lines start with seconds since start.

use std::sync::OnceLock;
use std::time::Instant;

use log::{LevelFilter, Log, Metadata, Record};

struct Logger;

static LOGGER: Logger = Logger;
/// Time of `init`; log lines show seconds since then (startup timing, event ordering).
static START: OnceLock<Instant> = OnceLock::new();

impl Log for Logger {
    fn enabled(&self, metadata: &Metadata) -> bool {
        // Only our own crates below debug level; dependencies only from warn up.
        metadata.target().starts_with("jantar") || metadata.level() <= log::Level::Warn
    }

    fn log(&self, record: &Record) {
        if self.enabled(record.metadata()) {
            let t = START.get().map_or(0.0, |s| s.elapsed().as_secs_f64());
            eprintln!("[{t:8.3} {:5}] {}", record.level(), record.args());
        }
    }

    fn flush(&self) {}
}

pub fn init() {
    START.get_or_init(Instant::now);
    let level = match std::env::var("JANTAR_LOG").as_deref() {
        Ok("error") => LevelFilter::Error,
        Ok("warn") => LevelFilter::Warn,
        Ok("debug") => LevelFilter::Debug,
        Ok("trace") => LevelFilter::Trace,
        _ => LevelFilter::Info,
    };
    if log::set_logger(&LOGGER).is_ok() {
        log::set_max_level(level);
    }
}
