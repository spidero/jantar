//! The night light: warmer colours in the evening (wlr-gamma-control-unstable-v1).
//!
//! When it should be on comes from `[night_light]`: from sunset to sunrise (the sun
//! worked out for the configured place or the place of the time zone, never looked up
//! online), between two times, or always; it fades in and out over `fade` minutes. The
//! colour of a temperature is applied to every monitor as a gamma table; at 6500 K the
//! tables are given back to the compositor, which restores the monitors' own.

use std::io::{Seek, Write};
use std::time::Duration;

use jantar_config::{NightLight, NightSchedule};
use jiff::ZonedDateTime;
use jiff::civil::Date;
use jiff::tz::TimeZone;
use smithay_client_toolkit::{
    dispatch2::Dispatch2,
    reexports::{
        client::{Connection, QueueHandle, globals::GlobalList, protocol::wl_output::WlOutput},
        protocols_wlr::gamma_control::v1::client::{
            zwlr_gamma_control_manager_v1::ZwlrGammaControlManagerV1,
            zwlr_gamma_control_v1::{self, ZwlrGammaControlV1},
        },
    },
};

use crate::shell::Shell;

/// Neutral: no change to the monitors' colours.
pub const NEUTRAL: u32 = 6500;
/// The longest wait between two checks (the schedule is worked out again after it).
const MAX_WAIT: Duration = Duration::from_secs(3600);
/// Steps while fading.
const FADE_STEP: Duration = Duration::from_secs(60);

// ---------------------------------------------------------------- the schedule

/// The temperature for `now` and how long it stays so (until the next check).
pub fn temperature(cfg: &NightLight, place: Option<(f64, f64)>, now: &ZonedDateTime) -> (u32, Duration) {
    let night = cfg.temperature.get();
    if !cfg.enabled || night >= NEUTRAL {
        return (NEUTRAL, MAX_WAIT);
    }
    let t = now.timestamp().as_second();
    let fade = i64::from(cfg.fade.get()) * 60;
    let nights = match cfg.schedule {
        NightSchedule::Always => return (night, MAX_WAIT),
        NightSchedule::Times => times_nights(cfg, now),
        NightSchedule::Sunset => match place {
            Some((lat, lon)) => match sun_nights(lat, lon, TimeZone::UTC.to_datetime(now.timestamp()).date())
            {
                Some(n) => n,
                None => return (night, MAX_WAIT),
            },
            None => times_nights(cfg, now),
        },
    };
    let warmth = nights
        .iter()
        .map(|&(s, e)| warmth(t, s, e, fade))
        .fold(0.0_f64, f64::max);
    let kelvin = (f64::from(NEUTRAL) - f64::from(NEUTRAL - night) * warmth).round() as u32;
    // Fading (its first and last second included): again in a minute. Else at the next
    // start of a fade (or of a night).
    let fading = fade > 0
        && nights
            .iter()
            .any(|&(s, e)| t >= s && t < e && (t - s < fade || e - t <= fade));
    let wait = if fading {
        FADE_STEP
    } else {
        nights
            .iter()
            .flat_map(|&(s, e)| [s, e - fade.min((e - s) / 2)])
            .filter(|&b| b > t)
            .min()
            .map_or(MAX_WAIT, |b| Duration::from_secs((b - t) as u64))
            .clamp(Duration::from_secs(1), MAX_WAIT)
    };
    (kelvin, wait)
}

/// How warm at `t` (0 = not at all, 1 = fully) in the night from `s` to `e`.
fn warmth(t: i64, s: i64, e: i64, fade: i64) -> f64 {
    if t < s || t >= e {
        return 0.0;
    }
    if fade == 0 {
        return 1.0;
    }
    let ramp = (t - s).min(e - t) as f64 / fade as f64;
    ramp.clamp(0.0, 1.0)
}

/// The nights by the configured times that may include `now`: the one that started
/// yesterday and the one starting today (in Unix seconds).
fn times_nights(cfg: &NightLight, now: &ZonedDateTime) -> Vec<(i64, i64)> {
    let (from, to) = (cfg.from.minutes(), cfg.to.minutes());
    if from == to {
        return Vec::new();
    }
    let today = now.date();
    [today.yesterday().ok(), Some(today)]
        .into_iter()
        .flatten()
        .filter_map(|day| {
            let start = at(now.time_zone(), day, from)?;
            let end_day = if to > from { day } else { day.tomorrow().ok()? };
            Some((start, at(now.time_zone(), end_day, to)?))
        })
        .collect()
}

/// `minutes` after midnight of `day`, local time, in Unix seconds (a time skipped by a
/// clock change counts as the hour after).
fn at(tz: &TimeZone, day: Date, minutes: u16) -> Option<i64> {
    let time = jiff::civil::Time::new((minutes / 60) as i8, (minutes % 60) as i8, 0, 0).ok()?;
    // `compatible`: a skipped time moves forward by the gap, a repeated one is the earlier.
    let t = tz
        .to_ambiguous_timestamp(day.to_datetime(time))
        .compatible()
        .ok()?;
    Some(t.as_second())
}

/// The nights (sunset to the next sunrise) around `day`; None in a polar night (always
/// night). A polar day gives no nights.
fn sun_nights(lat: f64, lon: f64, day: Date) -> Option<Vec<(i64, i64)>> {
    let mut nights = Vec::new();
    for d in [day.yesterday().ok(), Some(day)].into_iter().flatten() {
        let next = d.tomorrow().ok()?;
        match (sun(lat, lon, d), sun(lat, lon, next)) {
            (Sun::Night, _) | (_, Sun::Night) => return None,
            (Sun::RiseSet(_, set), Sun::RiseSet(rise, _)) => nights.push((set, rise)),
            _ => {}
        }
    }
    Some(nights)
}

#[derive(Debug, PartialEq)]
enum Sun {
    /// Sunrise and sunset, Unix seconds.
    RiseSet(i64, i64),
    /// The sun does not set.
    Day,
    /// The sun does not rise.
    Night,
}

/// Sunrise and sunset on `day` (UTC) at a place (the sunrise equation; within a minute
/// or two, enough here).
fn sun(lat: f64, lon: f64, day: Date) -> Sun {
    let noon = TimeZone::UTC
        .to_timestamp(day.at(12, 0, 0, 0))
        .map_or(0, |t| t.as_second());
    let n = ((noon as f64 / 86400.0 + 2440587.5) - 2451545.0 + 0.0008).round();
    let j = n - lon / 360.0;
    let m = (357.5291 + 0.98560028 * j).rem_euclid(360.0).to_radians();
    let c = 1.9148 * m.sin() + 0.02 * (2.0 * m).sin() + 0.0003 * (3.0 * m).sin();
    let l = (m.to_degrees() + c + 180.0 + 102.9372)
        .rem_euclid(360.0)
        .to_radians();
    let transit = 2451545.0 + j + 0.0053 * m.sin() - 0.0069 * (2.0 * l).sin();
    let decl = (l.sin() * 23.4397_f64.to_radians().sin()).asin();
    let phi = lat.to_radians();
    let cos_w = ((-0.833_f64).to_radians().sin() - phi.sin() * decl.sin()) / (phi.cos() * decl.cos());
    if cos_w > 1.0 {
        return Sun::Night;
    }
    if cos_w < -1.0 {
        return Sun::Day;
    }
    let w = cos_w.acos().to_degrees() / 360.0;
    let unix = |jd: f64| ((jd - 2440587.5) * 86400.0).round() as i64;
    Sun::RiseSet(unix(transit - w), unix(transit + w))
}

/// The place to watch the sun from: the configured one, else the main city of the
/// time zone (tzdata's zone1970.tab).
pub fn place(cfg: &NightLight) -> Option<(f64, f64)> {
    if let (Some(lat), Some(lon)) = (cfg.latitude, cfg.longitude) {
        return Some((lat.get(), lon.get()));
    }
    let zone = time_zone()?;
    ["/usr/share/zoneinfo/zone1970.tab", "/usr/share/zoneinfo/zone.tab"]
        .iter()
        .filter_map(|p| std::fs::read_to_string(p).ok())
        .find_map(|tab| zone_place(&tab, &zone))
}

/// The time zone's name, e.g. "Europe/Warsaw".
fn time_zone() -> Option<String> {
    if let Some(tz) = std::env::var("TZ").ok().filter(|s| !s.is_empty()) {
        let tz = tz.trim_start_matches(':');
        return Some(tz.split("zoneinfo/").last().unwrap_or(tz).to_string());
    }
    if let Ok(link) = std::fs::read_link("/etc/localtime") {
        let s = link.to_string_lossy();
        if let Some((_, zone)) = s.split_once("zoneinfo/") {
            return Some(zone.to_string());
        }
    }
    std::fs::read_to_string("/etc/timezone")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

/// The coordinates of `zone` in a zone.tab-style table.
fn zone_place(tab: &str, zone: &str) -> Option<(f64, f64)> {
    tab.lines()
        .filter(|l| !l.starts_with('#'))
        .map(|l| l.split('\t').collect::<Vec<_>>())
        .find(|f| f.get(2) == Some(&zone))
        .and_then(|f| iso6709(f[1]))
}

/// "+5215+02100" or "+521500+0210000" (ISO 6709, degrees and minutes [and seconds]).
fn iso6709(s: &str) -> Option<(f64, f64)> {
    let split = s[1..].find(['+', '-'])? + 1;
    let part = |p: &str, deg_digits: usize| -> Option<f64> {
        let sign = if p.starts_with('-') { -1.0 } else { 1.0 };
        let digits = &p[1..];
        if digits.len() < deg_digits + 2 || !digits.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        let num = |r: std::ops::Range<usize>| digits.get(r).and_then(|d| d.parse::<f64>().ok());
        let deg = num(0..deg_digits)?;
        let min = num(deg_digits..deg_digits + 2)?;
        let sec = num(deg_digits + 2..deg_digits + 4).unwrap_or(0.0);
        Some(sign * (deg + min / 60.0 + sec / 3600.0))
    };
    Some((part(&s[..split], 2)?, part(&s[split..], 3)?))
}

// ---------------------------------------------------------------- the colours

/// The colour of a white light of `kelvin`, scaled so that 6500 K is (1, 1, 1).
pub fn white(kelvin: u32) -> [f64; 3] {
    let raw = |k: u32| {
        let t = f64::from(k) / 100.0;
        let r = if t <= 66.0 {
            255.0
        } else {
            329.698727446 * (t - 60.0).powf(-0.1332047592)
        };
        let g = if t <= 66.0 {
            99.4708025861 * t.ln() - 161.1195681661
        } else {
            288.1221695283 * (t - 60.0).powf(-0.0755148492)
        };
        let b = if t >= 66.0 {
            255.0
        } else if t <= 19.0 {
            0.0
        } else {
            138.5177312231 * (t - 10.0).ln() - 305.0447927307
        };
        [r, g, b]
    };
    let (c, n) = (raw(kelvin), raw(NEUTRAL));
    [0, 1, 2].map(|i| (c[i] / n[i]).clamp(0.0, 1.0))
}

/// The gamma table for `kelvin`: `size` red values, then green, then blue.
pub fn ramp(kelvin: u32, size: usize) -> Vec<u16> {
    let w = white(kelvin);
    let last = size.saturating_sub(1).max(1) as f64;
    w.iter()
        .flat_map(|&c| (0..size).map(move |i| (i as f64 / last * c * 65535.0).round() as u16))
        .collect()
}

// ---------------------------------------------------------------- the compositor

struct Control {
    output: WlOutput,
    gamma: ZwlrGammaControlV1,
    /// Entries per channel, once the compositor says.
    size: Option<u32>,
}

/// The gamma tables of the monitors.
#[derive(Default)]
pub struct Night {
    manager: Option<ZwlrGammaControlManagerV1>,
    controls: Vec<Control>,
    /// Monitors whose tables another program holds (or that have none): not asked again
    /// until the night light is turned off and on.
    refused: Vec<WlOutput>,
    kelvin: u32,
}

impl Night {
    pub fn bind(globals: &GlobalList, qh: &QueueHandle<Shell>) -> Self {
        let manager = globals
            .bind::<ZwlrGammaControlManagerV1, _, _>(qh, 1..=1, ManagerData)
            .map_err(|e| log::info!("no night light: zwlr_gamma_control_manager_v1 missing ({e})"))
            .ok();
        Self {
            manager,
            kelvin: NEUTRAL,
            ..Self::default()
        }
    }

    pub fn kelvin(&self) -> u32 {
        self.kelvin
    }

    /// Show `kelvin` on `outputs` (all the monitors there are).
    pub fn set(&mut self, kelvin: u32, outputs: &[WlOutput], qh: &QueueHandle<Shell>) {
        let changed = kelvin != self.kelvin;
        self.kelvin = kelvin;
        if kelvin >= NEUTRAL {
            if !self.controls.is_empty() {
                log::info!("night light off");
            }
            for c in self.controls.drain(..) {
                c.gamma.destroy();
            }
            self.refused.clear();
            return;
        }
        let Some(manager) = &self.manager else { return };
        self.controls.retain(|c| {
            let keep = outputs.contains(&c.output);
            if !keep {
                c.gamma.destroy();
            }
            keep
        });
        self.refused.retain(|o| outputs.contains(o));
        for o in outputs {
            if !self.controls.iter().any(|c| &c.output == o) && !self.refused.contains(o) {
                let gamma = manager.get_gamma_control(o, qh, ControlData);
                self.controls.push(Control {
                    output: o.clone(),
                    gamma,
                    size: None,
                });
            }
        }
        if changed {
            log::debug!("night light: {kelvin} K");
            for c in &self.controls {
                apply(c, kelvin);
            }
        }
    }

    fn sized(&mut self, gamma: &ZwlrGammaControlV1, size: u32) {
        let kelvin = self.kelvin;
        if let Some(c) = self.controls.iter_mut().find(|c| &c.gamma == gamma) {
            c.size = Some(size);
            log::info!("night light: {kelvin} K on a monitor ({size} gamma steps)");
            apply(c, kelvin);
        }
    }

    fn failed(&mut self, gamma: &ZwlrGammaControlV1) {
        if let Some(i) = self.controls.iter().position(|c| &c.gamma == gamma) {
            let c = self.controls.remove(i);
            c.gamma.destroy();
            log::info!(
                "night light: a monitor's colours cannot be changed (no gamma, or another program has them)"
            );
            self.refused.push(c.output);
        }
    }
}

/// Send `kelvin`'s table to a monitor whose size is known.
fn apply(c: &Control, kelvin: u32) {
    let Some(size) = c.size.filter(|&s| s > 0) else {
        return;
    };
    let table = ramp(kelvin, size as usize);
    let bytes: Vec<u8> = table.iter().flat_map(|v| v.to_ne_bytes()).collect();
    let file = rustix::fs::memfd_create("jantar-gamma", rustix::fs::MemfdFlags::CLOEXEC)
        .map(std::fs::File::from)
        .map_err(std::io::Error::from)
        .and_then(|mut f| {
            f.write_all(&bytes)?;
            f.rewind()?;
            Ok(f)
        });
    match file {
        Ok(f) => {
            use std::os::fd::AsFd;
            c.gamma.set_gamma(f.as_fd());
        }
        Err(e) => log::warn!("night light: cannot make a gamma table: {e}"),
    }
}

pub struct ManagerData;

impl Dispatch2<ZwlrGammaControlManagerV1, Shell> for ManagerData {
    fn event(
        &self,
        _: &mut Shell,
        _: &ZwlrGammaControlManagerV1,
        _: <ZwlrGammaControlManagerV1 as smithay_client_toolkit::reexports::client::Proxy>::Event,
        _: &Connection,
        _: &QueueHandle<Shell>,
    ) {
    }
}

pub struct ControlData;

impl Dispatch2<ZwlrGammaControlV1, Shell> for ControlData {
    fn event(
        &self,
        shell: &mut Shell,
        gamma: &ZwlrGammaControlV1,
        event: zwlr_gamma_control_v1::Event,
        _: &Connection,
        _: &QueueHandle<Shell>,
    ) {
        match event {
            zwlr_gamma_control_v1::Event::GammaSize { size } => shell.night_mut().sized(gamma, size),
            zwlr_gamma_control_v1::Event::Failed => shell.night_mut().failed(gamma),
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use jantar_config::Bounded;

    fn local(y: i16, mo: i8, d: i8, h: i8, mi: i8) -> ZonedDateTime {
        jiff::civil::date(y, mo, d)
            .at(h, mi, 0, 0)
            .to_zoned_datetime(TimeZone::system())
            .expect("a valid time")
    }

    fn cfg(schedule: NightSchedule) -> NightLight {
        NightLight {
            enabled: true,
            schedule,
            ..NightLight::default()
        }
    }

    #[test]
    fn colours() {
        assert_eq!(white(6500), [1.0, 1.0, 1.0]);
        let warm = white(3000);
        assert!(warm[0] == 1.0 && warm[1] < 0.8 && warm[2] < warm[1], "{warm:?}");
        let table = ramp(6500, 4);
        assert_eq!(
            table,
            [
                0, 21845, 43690, 65535, 0, 21845, 43690, 65535, 0, 21845, 43690, 65535
            ]
        );
        assert_eq!(ramp(4000, 256).len(), 768);
    }

    #[test]
    fn times() {
        let c = cfg(NightSchedule::Times);
        // 21:00-07:00, fading for 30 minutes.
        assert_eq!(temperature(&c, None, &local(2026, 3, 10, 12, 0)).0, NEUTRAL);
        let (k, wait) = temperature(&c, None, &local(2026, 3, 10, 20, 0));
        assert_eq!((k, wait), (NEUTRAL, Duration::from_secs(3600)));
        // The first second of each fade is a fading one too.
        let (k, wait) = temperature(&c, None, &local(2026, 3, 10, 21, 0));
        assert_eq!((k, wait), (NEUTRAL, FADE_STEP));
        let (k, wait) = temperature(&c, None, &local(2026, 3, 11, 6, 30));
        assert_eq!((k, wait), (4000, FADE_STEP));
        let (k, wait) = temperature(&c, None, &local(2026, 3, 10, 21, 15));
        assert_eq!((k, wait), (5250, FADE_STEP));
        assert_eq!(temperature(&c, None, &local(2026, 3, 10, 23, 0)).0, 4000);
        assert_eq!(temperature(&c, None, &local(2026, 3, 11, 2, 0)).0, 4000);
        let (k, wait) = temperature(&c, None, &local(2026, 3, 11, 2, 0));
        assert_eq!((k, wait), (4000, MAX_WAIT));
        assert_eq!(temperature(&c, None, &local(2026, 3, 11, 6, 45)).0, 5250);
        assert_eq!(temperature(&c, None, &local(2026, 3, 11, 7, 0)).0, NEUTRAL);
        // Off, or always on.
        let off = NightLight {
            enabled: false,
            ..c.clone()
        };
        assert_eq!(temperature(&off, None, &local(2026, 3, 10, 23, 0)).0, NEUTRAL);
        let always = cfg(NightSchedule::Always);
        assert_eq!(temperature(&always, None, &local(2026, 3, 10, 12, 0)).0, 4000);
        // Within the same day, without fading.
        let day = NightLight {
            from: "13:00".to_string().try_into().expect("a time"),
            to: "14:00".to_string().try_into().expect("a time"),
            fade: Bounded::new(0),
            ..c
        };
        assert_eq!(temperature(&day, None, &local(2026, 3, 10, 13, 30)).0, 4000);
        assert_eq!(temperature(&day, None, &local(2026, 3, 10, 14, 30)).0, NEUTRAL);
    }

    #[test]
    fn the_sun() {
        // Warsaw, 21 June 2026: sunrise ~02:14 UTC, sunset ~19:01 UTC.
        let day = jiff::civil::date(2026, 6, 21);
        let Sun::RiseSet(rise, set) = sun(52.23, 21.01, day) else {
            panic!("the sun rises in Warsaw");
        };
        let utc = |t: i64| {
            jiff::Timestamp::from_second(t)
                .expect("a time")
                .to_zoned_datetime(TimeZone::UTC)
                .strftime("%H:%M")
                .to_string()
        };
        assert!(("02:10".."02:20").contains(&utc(rise).as_str()), "{}", utc(rise));
        assert!(("18:55".."19:05").contains(&utc(set).as_str()), "{}", utc(set));
        // Tromsø: midnight sun in June, polar night in December.
        assert_eq!(sun(69.65, 18.96, day), Sun::Day);
        let winter = jiff::civil::date(2026, 12, 21);
        assert_eq!(sun(69.65, 18.96, winter), Sun::Night);
        assert_eq!(sun_nights(69.65, 18.96, winter), None);
    }

    #[test]
    fn places() {
        assert_eq!(iso6709("+5215+02100"), Some((52.25, 21.0)));
        let (lat, lon) = iso6709("-332752-0703936").expect("a place");
        assert!(
            (lat + 33.4644).abs() < 1e-3 && (lon + 70.66).abs() < 1e-3,
            "{lat} {lon}"
        );
        assert_eq!(iso6709("+52"), None);
        let tab = "# comment\nPL\t+5215+02100\tEurope/Warsaw\nDE,DK\t+5230+01322\tEurope/Berlin\tmost\n";
        assert_eq!(zone_place(tab, "Europe/Berlin"), Some((52.5, 13.366666666666667)));
        assert_eq!(zone_place(tab, "Europe/Paris"), None);
    }
}
