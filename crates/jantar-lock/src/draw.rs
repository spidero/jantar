//! What a lock surface shows: the wallpaper blurred and darkened, the time and date, and
//! the password field (dots, a hint, or why the last try failed).

use fast_image_resize::{PixelType, ResizeAlg, ResizeOptions, Resizer, images::Image, images::ImageRef};
use jantar_config::{Color, Theme};
use jantar_ui::{Rect, Style, Text};
use tiny_skia::{FillRule, Paint, PathBuilder, Pixmap, PremultipliedColorU8, Stroke, Transform};

use crate::tr::{Lang, Msg, tr};

/// The wallpaper as decoded: RGB rows.
pub struct Picture {
    pub width: u32,
    pub height: u32,
    pub rgb: Vec<u8>,
}

/// The backdrop is drawn this many times smaller, blurred, then scaled up: a soft blur
/// for little work.
const SHRINK: u32 = 16;
const BLUR_PASSES: usize = 8;
/// How much of the picture's light is left (the text stays readable on any wallpaper).
const DARKEN: f32 = 0.5;

/// The blurred, darkened wallpaper (or the plain `color`) at `width`×`height`.
pub fn backdrop(picture: Option<&Picture>, color: Color, width: u32, height: u32) -> Option<Pixmap> {
    let mut pm = Pixmap::new(width, height)?;
    let small = picture.and_then(|p| shrink(p, width, height));
    let rgb = small.and_then(|(sw, sh, data)| grow(sw, sh, &data, width, height));
    match rgb {
        Some(rgb) => {
            for (px, c) in pm.pixels_mut().iter_mut().zip(rgb.as_chunks::<3>().0) {
                let d = |v: u8| (f32::from(v) * DARKEN) as u8;
                *px = PremultipliedColorU8::from_rgba(d(c[0]), d(c[1]), d(c[2]), 255).unwrap_or(*px);
            }
        }
        None => {
            let d = |v: u8| (f32::from(v) * DARKEN) as u8;
            pm.fill(tiny_skia::Color::from_rgba8(
                d(color.r),
                d(color.g),
                d(color.b),
                255,
            ));
        }
    }
    Some(pm)
}

/// The picture covering a `width`×`height` screen (cropped evenly), SHRINK times smaller,
/// box-blurred.
fn shrink(p: &Picture, width: u32, height: u32) -> Option<(u32, u32, Vec<u8>)> {
    let (sw, sh) = ((width / SHRINK).max(4), (height / SHRINK).max(4));
    let scale = (f64::from(sw) / f64::from(p.width)).max(f64::from(sh) / f64::from(p.height));
    let (cw, ch) = (f64::from(sw) / scale, f64::from(sh) / scale);
    let (cx, cy) = ((f64::from(p.width) - cw) / 2.0, (f64::from(p.height) - ch) / 2.0);
    let src = ImageRef::new(p.width, p.height, &p.rgb, PixelType::U8x3).ok()?;
    let mut dst = Image::new(sw, sh, PixelType::U8x3);
    let options = ResizeOptions::new().crop(cx, cy, cw, ch);
    Resizer::new().resize(&src, &mut dst, &options).ok()?;
    let mut data = dst.into_vec();
    // Repeated box blurs approach a Gaussian: smooth, without the boxes showing when scaled up.
    for _ in 0..BLUR_PASSES {
        blur(&mut data, sw as usize, sh as usize);
    }
    Some((sw, sh, data))
}

/// A 3×3 box blur of RGB rows (edges clamped).
fn blur(data: &mut [u8], w: usize, h: usize) {
    let src = data.to_vec();
    for y in 0..h {
        for x in 0..w {
            for c in 0..3 {
                let mut sum = 0u32;
                for dy in [-1i32, 0, 1] {
                    for dx in [-1i32, 0, 1] {
                        let sx = (x as i32 + dx).clamp(0, w as i32 - 1) as usize;
                        let sy = (y as i32 + dy).clamp(0, h as i32 - 1) as usize;
                        sum += u32::from(src[(sy * w + sx) * 3 + c]);
                    }
                }
                data[(y * w + x) * 3 + c] = (sum / 9) as u8;
            }
        }
    }
}

/// Scale the small picture up smoothly (bilinear: the blur's softness stays).
fn grow(sw: u32, sh: u32, data: &[u8], width: u32, height: u32) -> Option<Vec<u8>> {
    let src = ImageRef::new(sw, sh, data, PixelType::U8x3).ok()?;
    let mut dst = Image::new(width, height, PixelType::U8x3);
    let options =
        ResizeOptions::new().resize_alg(ResizeAlg::Convolution(fast_image_resize::FilterType::Bilinear));
    Resizer::new().resize(&src, &mut dst, &options).ok()?;
    Some(dst.into_vec())
}

/// The state of the password field.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Field {
    /// Nothing typed: the hint.
    Empty,
    /// This many characters typed.
    Typed(usize),
    /// PAM is checking.
    Checking,
    /// The last try failed (shown until something is typed).
    Wrong,
}

pub struct View<'a> {
    pub theme: &'a Theme,
    pub lang: Lang,
    pub time: &'a str,
    pub date: &'a str,
    pub user: &'a str,
    pub field: Field,
    /// Physical pixels per logical pixel.
    pub scale: f32,
    /// In the empty field instead of asking for the password.
    pub hint: Option<&'a str>,
    /// Typed text that may be seen (a user name, a code), instead of the dots.
    pub shown: Option<&'a str>,
    /// Under the field after [`Field::Wrong`], instead of "wrong password".
    pub problem: Option<&'a str>,
}

/// What the login screen has besides the lock's field.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Control {
    Field,
    PreviousUser,
    NextUser,
    Session,
    Restart,
    PowerOff,
}

fn paint(c: Color, alpha: f32) -> Paint<'static> {
    let mut p = Paint::default();
    p.set_color(tiny_skia::Color::from_rgba8(
        c.r,
        c.g,
        c.b,
        (f32::from(c.a) * alpha) as u8,
    ));
    p.anti_alias = true;
    p
}

fn rounded(x: f32, y: f32, w: f32, h: f32, r: f32) -> Option<tiny_skia::Path> {
    let mut pb = PathBuilder::new();
    pb.move_to(x + r, y);
    pb.line_to(x + w - r, y);
    pb.quad_to(x + w, y, x + w, y + r);
    pb.line_to(x + w, y + h - r);
    pb.quad_to(x + w, y + h, x + w - r, y + h);
    pb.line_to(x + r, y + h);
    pb.quad_to(x, y + h, x, y + h - r);
    pb.line_to(x, y + r);
    pb.quad_to(x, y, x + r, y);
    pb.close();
    pb.finish()
}

/// Text centred on `cx` with its top at `y`.
fn centered(pm: &mut Pixmap, text: &mut Text, s: &str, style: &Style, cx: f32, y: f32) -> u32 {
    let (w, h) = text.measure(s, style);
    let clip = Rect {
        x: 0,
        y: 0,
        w: pm.width(),
        h: pm.height(),
    };
    text.draw(pm, s, style, (cx - w as f32 / 2.0) as i32, y as i32, clip);
    h
}

/// `centered` straight over the backdrop, with a soft shadow: the picture may be light there.
fn over(pm: &mut Pixmap, text: &mut Text, s: &str, style: &Style, cx: f32, y: f32, scale: f32) -> u32 {
    let off = (1.5 * scale).round().max(1.0);
    let shadow = Style {
        color: Color {
            a: 90,
            ..Color::rgb(0, 0, 0)
        },
        ..*style
    };
    centered(pm, text, s, &shadow, cx + off, y + off);
    centered(pm, text, s, style, cx, y)
}

/// The color of the text over the backdrop, which is always dark: the theme's text, or in a
/// light theme (dark text) a warm white.
fn on_backdrop(theme: &Theme) -> Color {
    if theme.foreground.luminance() > 0.5 {
        theme.foreground
    } else {
        Color::rgb(0xff, 0xf8, 0xee)
    }
}

/// Draw the clock and the field over `pm` (which holds the backdrop).
pub fn view(pm: &mut Pixmap, text: &mut Text, v: &View) {
    let s = v.scale;
    let (w, h) = (pm.width() as f32, pm.height() as f32);
    let cx = w / 2.0;
    let fg = v.theme.foreground;
    let accent = v.theme.accent;
    let font = v.theme.font.as_str();
    let style = |px: f32, color: Color| Style {
        font,
        px: px * s,
        color,
    };
    let clear = on_backdrop(v.theme);
    let dim = Color {
        a: (f32::from(clear.a) * 0.85) as u8,
        ..clear
    };

    // The time, large, a little above the middle; the date under it.
    let mut y = h * 0.5 - 190.0 * s;
    y += over(pm, text, v.time, &style(96.0, clear), cx, y, s) as f32;
    over(pm, text, v.date, &style(20.0, dim), cx, y + 4.0 * s, s);

    // The user and the field.
    let (bw, bh) = (360.0 * s, 52.0 * s);
    let (bx, by) = (cx - bw / 2.0, h * 0.5 + 30.0 * s);
    over(pm, text, v.user, &style(16.0, dim), cx, by - 32.0 * s, s);
    if let Some(path) = rounded(bx, by, bw, bh, bh / 2.0) {
        let bg = v.theme.background;
        pm.fill_path(
            &path,
            &paint(bg, 0.85),
            FillRule::Winding,
            Transform::identity(),
            None,
        );
        let edge = match v.field {
            Field::Wrong => paint(accent, 1.0),
            Field::Typed(_) | Field::Checking => paint(accent, 0.8),
            Field::Empty => paint(fg, 0.25),
        };
        let stroke = Stroke {
            width: 1.5 * s,
            ..Stroke::default()
        };
        pm.stroke_path(&path, &edge, &stroke, Transform::identity(), None);
    }
    let mid = by + bh / 2.0;
    match v.field {
        Field::Typed(_) if v.shown.is_some() => {
            let st = style(16.0, fg);
            let s = v.shown.unwrap_or_default();
            let (_, th) = text.measure(s, &st);
            centered(pm, text, s, &st, cx, mid - th as f32 / 2.0);
        }
        Field::Typed(n) => {
            // One dot a character (at most as many as fit).
            let gap = 16.0 * s;
            let n = n.min(((bw - bh) / gap) as usize);
            let x0 = cx - (n.saturating_sub(1)) as f32 * gap / 2.0;
            for i in 0..n {
                if let Some(dot) = PathBuilder::from_circle(x0 + i as f32 * gap, mid, 4.5 * s) {
                    pm.fill_path(
                        &dot,
                        &paint(fg, 1.0),
                        FillRule::Winding,
                        Transform::identity(),
                        None,
                    );
                }
            }
        }
        field => {
            let msg = match field {
                Field::Checking => tr(v.lang, Msg::Checking),
                _ => v.hint.unwrap_or(tr(v.lang, Msg::Password)),
            };
            let st = style(16.0, Color { a: 150, ..fg });
            let (_, th) = text.measure(msg, &st);
            centered(pm, text, msg, &st, cx, mid - th as f32 / 2.0);
        }
    }
    if v.field == Field::Wrong {
        // The field's edge takes the accent; the words must read on any wallpaper.
        over(
            pm,
            text,
            v.problem.unwrap_or(tr(v.lang, Msg::Wrong)),
            &style(15.0, clear),
            cx,
            by + bh + 14.0 * s,
            s,
        );
    }
}

/// The login screen's controls over [`view`]: the arrows beside the user, the session under the
/// field, restart and power off at the bottom. Returns where they are, in logical pixels
/// (x, y, width, height).
pub fn controls(
    pm: &mut Pixmap,
    text: &mut Text,
    v: &View,
    session: Option<&str>,
    focus: Control,
) -> Vec<(Control, [f32; 4])> {
    let s = v.scale;
    let (w, h) = (pm.width() as f32, pm.height() as f32);
    let clear = on_backdrop(v.theme);
    let style = |px: f32| Style {
        font: v.theme.font.as_str(),
        px: px * s,
        color: clear,
    };
    let mut hits = Vec::new();
    let mut hit = |c: Control, x: f32, y: f32, w: f32, h: f32| hits.push((c, [x / s, y / s, w / s, h / s]));

    let (bw, bh) = (360.0 * s, 52.0 * s);
    let (bx, by) = ((w - bw) / 2.0, h * 0.5 + 30.0 * s);
    hit(Control::Field, bx, by, bw, bh);
    let side = 36.0 * s;
    for (control, arrow, x) in [
        (Control::PreviousUser, "‹", bx),
        (Control::NextUser, "›", bx + bw - side),
    ] {
        let y = by - 40.0 * s;
        let st = style(24.0);
        let (_, th) = text.measure(arrow, &st);
        over(
            pm,
            text,
            arrow,
            &st,
            x + side / 2.0,
            y + (side - th as f32) / 2.0,
            s,
        );
        hit(control, x, y, side, side);
    }

    let (restart, power_off) = (tr(v.lang, Msg::Restart), tr(v.lang, Msg::PowerOff));
    let mut width = |label: &str| text.measure(label, &style(15.0)).0 as f32;
    let off = (width(restart) - width(power_off)) / 2.0;

    // A button of text: a pill, plainer until it has the focus.
    let mut button = |control: Control, label: &str, x: f32, y: f32, align: f32| {
        let st = style(15.0);
        let (tw, th) = text.measure(label, &st);
        let (pw, ph) = (tw as f32 + 32.0 * s, 34.0 * s);
        let x = x - pw * align;
        if let Some(path) = rounded(x, y, pw, ph, ph / 2.0) {
            let none = Transform::identity();
            pm.fill_path(
                &path,
                &paint(Color::rgb(0, 0, 0), 0.25),
                FillRule::Winding,
                none,
                None,
            );
            if focus == control {
                let stroke = Stroke {
                    width: 2.0 * s,
                    ..Stroke::default()
                };
                pm.stroke_path(&path, &paint(clear, 0.9), &stroke, none, None);
            }
        }
        over(pm, text, label, &st, x + pw / 2.0, y + (ph - th as f32) / 2.0, s);
        hit(control, x, y, pw, ph);
    };
    if let Some(name) = session {
        let label = format!("{}: {name}", tr(v.lang, Msg::Session));
        button(Control::Session, &label, w / 2.0, by + bh + 52.0 * s, 0.5);
    }
    // The two together in the middle, whatever their words' lengths are.
    let y = h - 34.0 * s - 28.0 * s;
    button(Control::Restart, restart, w / 2.0 + off - 8.0 * s, y, 1.0);
    button(Control::PowerOff, power_off, w / 2.0 + off + 8.0 * s, y, 0.0);
    hits
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_over_the_backdrop_reads_in_every_scheme() {
        // The plain color wallpaper, darkened as `backdrop` does.
        for scheme in ["light", "jantar", "dark", "contrast"] {
            let toml = format!("version = 1\n[theme]\nscheme = \"{scheme}\"\n");
            let theme = jantar_config::parse(&toml).expect(scheme).config.theme;
            let half = |c: u8| (f32::from(c) * DARKEN) as u8;
            for wall in [
                Color::rgb(0x3b, 0x2c, 0x20),
                Color::rgb(0, 0, 0),
                Color::rgb(200, 200, 200),
            ] {
                let back = Color::rgb(half(wall.r), half(wall.g), half(wall.b));
                let contrast = on_backdrop(&theme).contrast(back);
                assert!(contrast >= 4.5, "{scheme} on {back}: {contrast}");
            }
        }
    }

    #[test]
    fn the_backdrop_covers_the_screen_and_is_darker() {
        let picture = Picture {
            width: 64,
            height: 32,
            rgb: vec![200; 64 * 32 * 3],
        };
        let pm = backdrop(Some(&picture), Color::rgb(0, 0, 0), 320, 240);
        let pm = pm.map(|p| (p.width(), p.height(), p.pixels()[0].red()));
        assert_eq!(pm, Some((320, 240, 100)));
        let plain = backdrop(None, Color::rgb(100, 100, 100), 10, 10).map(|p| p.pixels()[0].red());
        assert_eq!(plain, Some(50));
    }
}
