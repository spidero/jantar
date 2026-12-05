//! Between the saved layout in `jantar.toml` (`[[display]]`) and [`Setting`]s.

use jantar_config::{DisplayLayout, Seen, parse_mode};

use crate::{Display, Setting, Transform};

/// Clockwise degrees of a transform (flips are not offered; they count as their rotation).
pub fn degrees(t: Transform) -> u16 {
    match t {
        Transform::_90 | Transform::Flipped90 => 90,
        Transform::_180 | Transform::Flipped180 => 180,
        Transform::_270 | Transform::Flipped270 => 270,
        _ => 0,
    }
}

pub fn transform(degrees: u16) -> Transform {
    match degrees {
        90 => Transform::_90,
        180 => Transform::_180,
        270 => Transform::_270,
        _ => Transform::Normal,
    }
}

/// Monitor `d` for matching saved entries and profiles.
pub fn seen(d: &Display) -> Seen<'_> {
    Seen {
        name: &d.name,
        make: &d.make,
        model: &d.model,
        serial: Some(&d.serial),
        description: &d.description,
        enabled: d.enabled,
    }
}

/// What `saved` asks of monitor `d` (its current state where `saved` leaves a value out).
pub fn wanted(d: &Display, saved: &DisplayLayout) -> Setting {
    let mut s = Setting::current(d);
    if saved.problem().is_some() {
        // A broken entry only places the monitor.
        s.position = Some((saved.position[0], saved.position[1]));
        return s;
    }
    s.enabled = saved.enabled;
    s.position = Some((saved.position[0], saved.position[1]));
    if let Some(mode) = parse_mode(&saved.mode) {
        s.mode = Some(mode);
    }
    if saved.scale > 0.0 {
        s.scale = Some(saved.scale);
    }
    s.transform = Some(transform(saved.rotation));
    s
}

/// The saved form of monitor `d` set as `s`.
pub fn to_saved(d: &Display, s: &Setting) -> DisplayLayout {
    // The connector name is kept when the monitor has no serial number (two of one
    // model would look the same otherwise).
    let keep_name = d.serial.is_empty();
    let (x, y) = s.position.unwrap_or(d.position);
    DisplayLayout {
        make: d.make.clone(),
        model: d.model.clone(),
        serial: d.serial.clone(),
        name: if keep_name { d.name.clone() } else { String::new() },
        enabled: s.enabled,
        position: [x, y],
        mode: s.mode.map(mode_text).unwrap_or_default(),
        scale: s.scale.unwrap_or(0.0),
        rotation: degrees(s.transform.unwrap_or(Transform::Normal)),
        primary: false,
    }
}

/// `1920x1080@60` / `1920x1080@59.94` / `1920x1080` (refresh unknown).
pub fn mode_text((w, h, refresh): (i32, i32, i32)) -> String {
    crate::Mode {
        width: w,
        height: h,
        refresh,
        preferred: false,
    }
    .label()
}

/// Whether applying `s` would change monitor `d`.
pub fn differs(d: &Display, s: &Setting) -> bool {
    if s.enabled != d.enabled {
        return true;
    }
    if !s.enabled {
        return false;
    }
    let mode_differs = match (s.mode, d.current_mode) {
        (Some((w, h, r)), Some(m)) => {
            w != m.width || h != m.height || (r != 0 && (r - m.refresh).abs() > 500)
        }
        (Some(_), None) => true,
        (None, _) => false,
    };
    mode_differs
        || s.position.is_some_and(|p| p != d.position)
        || s.scale.is_some_and(|v| (v - d.scale).abs() > 1e-3)
        || s.transform.is_some_and(|t| degrees(t) != degrees(d.transform))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Mode;

    fn display() -> Display {
        let mode = Mode {
            width: 1920,
            height: 1080,
            refresh: 60_000,
            preferred: true,
        };
        Display {
            name: "DP-1".into(),
            description: String::new(),
            make: "BNQ".into(),
            model: "BenQ".into(),
            serial: "A".into(),
            physical_mm: (0, 0),
            enabled: true,
            modes: vec![mode],
            current_mode: Some(mode),
            position: (0, 0),
            transform: Transform::Normal,
            scale: 1.0,
            adaptive_sync: None,
        }
    }

    #[test]
    fn round_trip_and_differences() {
        let d = display();
        let current = Setting::current(&d);
        assert!(!differs(&d, &current));
        let saved = to_saved(&d, &current);
        assert_eq!(saved.mode, "1920x1080@60");
        assert_eq!(saved.rotation, 0);
        assert!(saved.name.is_empty(), "identified by make/model/serial");
        assert!(!differs(&d, &wanted(&d, &saved)));

        let moved = DisplayLayout {
            position: [1920, 0],
            scale: 1.5,
            rotation: 90,
            ..saved.clone()
        };
        let w = wanted(&d, &moved);
        assert!(differs(&d, &w));
        assert_eq!(
            (w.position, w.scale, w.transform),
            (Some((1920, 0)), Some(1.5), Some(Transform::_90))
        );

        // 59.94 Hz asked, 60 Hz shown: the same mode for our purposes.
        let close = DisplayLayout {
            mode: "1920x1080@59.94".into(),
            ..saved.clone()
        };
        assert!(!differs(&d, &wanted(&d, &close)));
        let off = DisplayLayout {
            enabled: false,
            ..saved
        };
        assert!(differs(&d, &wanted(&d, &off)));
    }
}
