//! Layout and drawing of the window: the panels, the function key bar, the dialog and
//! the progress of a running operation. Everything in buffer (physical) pixels.

use std::collections::HashMap;
use std::path::Path;

use jantar_config::{Color, Lang};
use jantar_ui::{Rect, Style, Text, line_height};
use jantar_xdg::{icons::Icons, mime::MimeDb};
use tiny_skia::{Paint, Pixmap, PixmapPaint, Transform};

use crate::dialog::Dialog;
use crate::ops::{Job, Kind};
use crate::panel::{Entry, Panel};
use crate::tr::{self, Msg, tr};

/// Commands of the function key bar (also reached by their keys).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cmd {
    Copy,
    Move,
    NewFolder,
    Trash,
    Hidden,
    Panels,
    Quit,
}

/// The bar: key label, text, command.
pub const KEYS: [(&str, Msg, Cmd); 7] = [
    ("F5", Msg::Copy, Cmd::Copy),
    ("F6", Msg::Move, Cmd::Move),
    ("F7", Msg::NewFolder, Cmd::NewFolder),
    ("F8", Msg::ToTrash, Cmd::Trash),
    ("^H", Msg::Hidden, Cmd::Hidden),
    ("^P", Msg::Panels, Cmd::Panels),
    ("F10", Msg::Quit, Cmd::Quit),
];

/// Theme colors and font.
pub struct Look {
    pub bg: Color,
    pub fg: Color,
    pub accent: Color,
    pub font: String,
    /// Font size in logical pixels.
    pub font_px: f32,
}

/// Where a panel is in the window.
#[derive(Debug, Clone, Copy)]
pub struct PanelBox {
    pub index: usize,
    pub x: u32,
    pub w: u32,
    pub head_y: u32,
    pub rows_y: u32,
    pub rows: usize,
    pub foot_y: u32,
}

#[derive(Debug, Clone)]
pub struct Layout {
    pub w: u32,
    pub h: u32,
    /// Scale factor (buffer pixels per logical pixel).
    pub s: f32,
    pub px: f32,
    pub lh: u32,
    pub path_h: u32,
    pub row_h: u32,
    pub bar: Rect,
    pub panels: Vec<PanelBox>,
}

/// What is under the pointer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Hit {
    /// An entry (index in the listing, `top` not added) of a panel.
    Row {
        panel: usize,
        row: usize,
    },
    /// Elsewhere on a panel.
    Panel(usize),
    Key(Cmd),
    Nothing,
}

fn dp(s: f32, v: f32) -> u32 {
    (v * s).round() as u32
}

impl Layout {
    /// The layout of a `w`×`h` buffer at scale `s`, showing panels `visible`.
    pub fn new(w: u32, h: u32, s: f32, font_px: f32, visible: &[usize]) -> Self {
        let px = font_px * s;
        let lh = line_height(px);
        let path_h = lh + dp(s, 12.0);
        let head_h = lh + dp(s, 6.0);
        let row_h = lh.max(dp(s, 16.0)) + dp(s, 8.0);
        let foot_h = lh + dp(s, 10.0);
        let bar_h = lh + dp(s, 14.0);
        let bar = Rect {
            x: 0,
            y: h.saturating_sub(bar_h),
            w,
            h: bar_h,
        };
        let gap = dp(s, 1.0).max(1);
        let n = visible.len().max(1) as u32;
        let each = w.saturating_sub(gap * (n - 1)) / n;
        let foot_y = bar.y.saturating_sub(foot_h);
        let rows_y = path_h + head_h;
        let rows = (foot_y.saturating_sub(rows_y) / row_h.max(1)) as usize;
        let panels = visible
            .iter()
            .enumerate()
            .map(|(i, &index)| {
                let x = i as u32 * (each + gap);
                PanelBox {
                    index,
                    x,
                    w: if i as u32 == n - 1 { w - x } else { each },
                    head_y: path_h,
                    rows_y,
                    rows: rows.max(1),
                    foot_y,
                }
            })
            .collect();
        Self {
            w,
            h,
            s,
            px,
            lh,
            path_h,
            row_h,
            bar,
            panels,
        }
    }

    pub fn rows(&self) -> usize {
        self.panels.first().map_or(1, |p| p.rows)
    }

    pub fn hit(&self, x: i32, y: i32) -> Hit {
        let (x, y) = (x.max(0) as u32, y.max(0) as u32);
        if y >= self.bar.y {
            let each = self.w / KEYS.len() as u32;
            // The last cell takes the rest of the width.
            let i = ((x / each.max(1)) as usize).min(KEYS.len() - 1);
            return KEYS.get(i).map_or(Hit::Nothing, |k| Hit::Key(k.2));
        }
        for p in &self.panels {
            if x >= p.x && x < p.x + p.w {
                if y >= p.rows_y && y < p.rows_y + p.rows as u32 * self.row_h {
                    let row = ((y - p.rows_y) / self.row_h) as usize;
                    return Hit::Row { panel: p.index, row };
                }
                return Hit::Panel(p.index);
            }
        }
        Hit::Nothing
    }
}

/// What to draw.
pub struct Scene<'a> {
    pub panels: [&'a Panel; 2],
    pub active: usize,
    /// Free bytes on each panel's file system.
    pub free: [Option<u64>; 2],
    pub dialog: Option<&'a Dialog>,
    pub job: Option<&'a Job>,
    pub lang: Lang,
    pub home: Option<&'a Path>,
}

/// File type icons, rendered once per size.
pub struct IconCache {
    icons: Icons,
    mime: MimeDb,
    px: u32,
    map: HashMap<String, Option<Pixmap>>,
}

impl IconCache {
    pub fn new() -> Self {
        Self {
            icons: Icons::new(),
            mime: MimeDb::load(),
            px: 0,
            map: HashMap::new(),
        }
    }

    fn get(&mut self, dir: &Path, e: &Entry, px: u32) -> Option<&Pixmap> {
        if px != self.px {
            self.map.clear();
            self.px = px;
        }
        let names: Vec<String> = if e.is_parent() {
            vec!["go-up".into(), "folder".into()]
        } else if e.dir {
            vec!["folder".into()]
        } else {
            self.mime.icon_names(&dir.join(&e.name))
        };
        let key = names.join(",");
        if !self.map.contains_key(&key) {
            let refs: Vec<&str> = names.iter().map(String::as_str).collect();
            let icon = self
                .icons
                .lookup_any(&refs, px, 1)
                .and_then(|p| jantar_xdg::icons::render(&p, px));
            self.map.insert(key.clone(), icon);
        }
        self.map.get(&key).and_then(Option::as_ref)
    }
}

fn mix(a: Color, b: Color, t: f32) -> Color {
    let m = |x: u8, y: u8| (f32::from(x) + (f32::from(y) - f32::from(x)) * t).round() as u8;
    Color {
        r: m(a.r, b.r),
        g: m(a.g, b.g),
        b: m(a.b, b.b),
        a: 255,
    }
}

/// Black or white, whichever reads better on `c`.
fn on(c: Color) -> Color {
    let (white, black) = (Color::rgb(255, 255, 255), Color::rgb(24, 24, 24));
    if c.contrast(white) >= c.contrast(black) {
        white
    } else {
        black
    }
}

fn fill(pm: &mut Pixmap, x: u32, y: u32, w: u32, h: u32, c: Color) {
    let Some(rect) = tiny_skia::Rect::from_xywh(x as f32, y as f32, w as f32, h as f32) else {
        return;
    };
    let mut paint = Paint::default();
    paint.set_color_rgba8(c.r, c.g, c.b, c.a);
    paint.anti_alias = false;
    pm.fill_rect(rect, &paint, Transform::identity(), None);
}

fn outline(pm: &mut Pixmap, x: u32, y: u32, w: u32, h: u32, t: u32, c: Color) {
    fill(pm, x, y, w, t, c);
    fill(pm, x, (y + h).saturating_sub(t), w, t, c);
    fill(pm, x, y, t, h, c);
    fill(pm, (x + w).saturating_sub(t), y, t, h, c);
}

/// A path for the title line: `~` for the home folder, the Trash by its name.
pub fn shown_path(panel: &Panel, lang: Lang, home: Option<&Path>) -> String {
    if let Some(root) = &panel.trash_root
        && let Ok(rest) = panel.dir.strip_prefix(root)
    {
        let rest = rest.display().to_string();
        let trash = tr(lang, Msg::Trash);
        return if rest.is_empty() {
            trash.into()
        } else {
            format!("{trash}/{rest}")
        };
    }
    match home.and_then(|h| panel.dir.strip_prefix(h).ok()) {
        Some(rest) if rest.as_os_str().is_empty() => "~".into(),
        Some(rest) => format!("~/{}", rest.display()),
        None => panel.dir.display().to_string(),
    }
}

fn date(mtime: i64) -> String {
    jiff::Timestamp::from_second(mtime)
        .ok()
        .map(|t| t.to_zoned_datetime(jiff::tz::TimeZone::system()))
        .and_then(|z| jantar_config::time::format("%Y-%m-%d %H:%M", &z))
        .unwrap_or_default()
}

pub fn draw(
    pm: &mut Pixmap,
    text: &mut Text,
    icons: &mut IconCache,
    look: &Look,
    lay: &Layout,
    scene: &Scene,
) {
    pm.fill(tiny_skia::Color::from_rgba8(look.bg.r, look.bg.g, look.bg.b, 255));
    let divider = mix(look.bg, look.fg, 0.15);
    fill(pm, 0, 0, lay.w, lay.bar.y, divider);
    for b in &lay.panels {
        draw_panel(pm, text, icons, look, lay, b, scene);
    }
    draw_bar(pm, text, look, lay, scene);
    if let Some(d) = scene.dialog {
        draw_dialog(pm, text, look, lay, d, scene.lang);
    }
}

fn style<'a>(look: &'a Look, px: f32, color: Color) -> Style<'a> {
    Style {
        font: &look.font,
        px,
        color,
    }
}

fn draw_panel(
    pm: &mut Pixmap,
    text: &mut Text,
    icons: &mut IconCache,
    look: &Look,
    lay: &Layout,
    b: &PanelBox,
    scene: &Scene,
) {
    let s = lay.s;
    let panel = scene.panels[b.index];
    let active = scene.active == b.index;
    let pad = dp(s, 10.0);
    let muted = mix(look.fg, look.bg, 0.45);
    let clip = Rect {
        x: b.x,
        y: 0,
        w: b.w,
        h: lay.bar.y,
    };
    fill(pm, b.x, 0, b.w, lay.bar.y, look.bg);

    // Title: the folder, in the accent color on the active panel.
    let (title_bg, title_fg) = if active {
        (look.accent, on(look.accent))
    } else {
        (mix(look.bg, look.fg, 0.08), look.fg)
    };
    fill(pm, b.x, 0, b.w, lay.path_h, title_bg);
    let path = shown_path(panel, scene.lang, scene.home);
    let st = style(look, lay.px, title_fg);
    let shown = text.ellipsize(&path, &st, b.w.saturating_sub(2 * pad));
    let ty = (lay.path_h.saturating_sub(lay.lh) / 2) as i32;
    text.draw(pm, &shown, &st, (b.x + pad) as i32, ty, clip);

    // Column heads.
    let small = lay.px * 0.86;
    let hs = style(look, small, muted);
    let size_w = text.measure("999,9 MB", &style(look, lay.px, look.fg)).0;
    let date_w = text.measure("2026-12-31 23:59", &style(look, lay.px, look.fg)).0;
    let show_date = b.w > 3 * (size_w + date_w) / 2 + dp(s, 160.0);
    let right = b.x + b.w - pad;
    let date_x = right.saturating_sub(date_w);
    let size_right = if show_date { date_x - dp(s, 16.0) } else { right };
    let icon_px = dp(s, 16.0);
    let name_x = b.x + pad + icon_px + dp(s, 8.0);
    let name_w = size_right.saturating_sub(size_w + dp(s, 12.0) + name_x);
    let hy = (b.head_y + (b.rows_y - b.head_y).saturating_sub(line_height(small)) / 2) as i32;
    text.draw(pm, tr(scene.lang, Msg::Name), &hs, name_x as i32, hy, clip);
    let size_head = tr(scene.lang, Msg::Size);
    let sw = text.measure(size_head, &hs).0;
    text.draw(pm, size_head, &hs, size_right.saturating_sub(sw) as i32, hy, clip);
    if show_date {
        text.draw(pm, tr(scene.lang, Msg::Modified), &hs, date_x as i32, hy, clip);
    }
    fill(
        pm,
        b.x + pad,
        b.rows_y - dp(s, 1.0).max(1),
        b.w - 2 * pad,
        dp(s, 1.0).max(1),
        mix(look.bg, look.fg, 0.12),
    );

    // Entries.
    let zebra = mix(look.bg, look.fg, 0.03);
    for (row, entry) in panel.entries.iter().enumerate().skip(panel.top).take(b.rows) {
        let y = b.rows_y + (row - panel.top) as u32 * lay.row_h;
        let cursor = row == panel.cursor;
        let marked = panel.marked.contains(&entry.name);
        if (row - panel.top) % 2 == 1 {
            fill(pm, b.x, y, b.w, lay.row_h, zebra);
        }
        let mut fg = if marked { look.accent } else { look.fg };
        let mut sub = muted;
        if cursor && active {
            let c = if scene.dialog.is_some() {
                mix(look.bg, look.accent, 0.5)
            } else {
                look.accent
            };
            fill(pm, b.x + dp(s, 4.0), y, b.w - dp(s, 8.0), lay.row_h, c);
            fg = on(c);
            sub = mix(fg, c, 0.25);
        } else if cursor {
            outline(
                pm,
                b.x + dp(s, 4.0),
                y,
                b.w - dp(s, 8.0),
                lay.row_h,
                dp(s, 1.0).max(1),
                look.accent,
            );
        }
        if marked {
            let bar = if cursor && active { fg } else { look.accent };
            fill(
                pm,
                b.x + dp(s, 4.0),
                y + dp(s, 3.0),
                dp(s, 3.0),
                lay.row_h - dp(s, 6.0),
                bar,
            );
        }
        if let Some(icon) = icons.get(&panel.dir, entry, icon_px) {
            let iy = y + (lay.row_h.saturating_sub(icon.height())) / 2;
            pm.draw_pixmap(
                (b.x + pad) as i32,
                iy as i32,
                icon.as_ref(),
                &PixmapPaint::default(),
                Transform::identity(),
                None,
            );
        }
        let ty = (y + (lay.row_h.saturating_sub(lay.lh)) / 2) as i32;
        let st = style(look, lay.px, fg);
        let name = if entry.link && !entry.is_parent() {
            format!("{} →", entry.name)
        } else {
            entry.name.clone()
        };
        let name = text.ellipsize(&name, &st, name_w);
        text.draw(pm, &name, &st, name_x as i32, ty, clip);
        let size = if entry.dir {
            String::new()
        } else {
            tr::size(scene.lang, entry.size)
        };
        let ss = style(look, lay.px, sub);
        let w = text.measure(&size, &ss).0;
        text.draw(pm, &size, &ss, size_right.saturating_sub(w) as i32, ty, clip);
        if show_date && !entry.is_parent() {
            text.draw(pm, &date(entry.mtime), &ss, date_x as i32, ty, clip);
        }
    }

    // Footer: counts, marked, free space.
    fill(
        pm,
        b.x + pad,
        b.foot_y,
        b.w - 2 * pad,
        dp(s, 1.0).max(1),
        mix(look.bg, look.fg, 0.12),
    );
    let (dirs, files) = panel.counts();
    let lang = scene.lang;
    let mut foot = format!(
        // "label: n" needs no plural forms in any language.
        "{}: {dirs}, {}: {files}",
        tr(lang, Msg::Folders),
        tr(lang, Msg::Files)
    );
    if !panel.marked.is_empty() {
        foot += &format!(
            " · {}: {} ({})",
            tr(lang, Msg::Marked),
            panel.marked.len(),
            tr::size(lang, panel.marked_size())
        );
    }
    if let Some(free) = scene.free[b.index] {
        foot += &format!(" · {}: {}", tr(lang, Msg::Free), tr::size(lang, free));
    }
    let fs = style(look, small, muted);
    let foot = text.ellipsize(&foot, &fs, b.w.saturating_sub(2 * pad));
    let fy = (b.foot_y + (lay.bar.y - b.foot_y).saturating_sub(line_height(small)) / 2) as i32;
    text.draw(pm, &foot, &fs, (b.x + pad) as i32, fy, clip);
}

fn draw_bar(pm: &mut Pixmap, text: &mut Text, look: &Look, lay: &Layout, scene: &Scene) {
    let s = lay.s;
    let bar = lay.bar;
    let bg = mix(look.bg, look.fg, 0.07);
    fill(pm, 0, bar.y, bar.w, bar.h, bg);
    let ty = (bar.y + bar.h.saturating_sub(lay.lh) / 2) as i32;
    if let Some(job) = scene.job {
        // A running operation takes the bar: what, how far, Esc to stop.
        let what = match job.kind {
            Kind::Copy => Msg::Copying,
            Kind::Move => Msg::Moving,
            Kind::Trash => Msg::Trashing,
        };
        let part = if job.total == 0 {
            0.0
        } else {
            job.done as f32 / job.total as f32
        };
        fill(
            pm,
            0,
            bar.y,
            (bar.w as f32 * part) as u32,
            bar.h,
            mix(bg, look.accent, 0.35),
        );
        let line = format!(
            "{} {}/{}: {}  (Esc)",
            tr(scene.lang, what),
            (job.done + 1).min(job.total),
            job.total,
            job.name
        );
        let st = style(look, lay.px, look.fg);
        let line = text.ellipsize(&line, &st, bar.w.saturating_sub(dp(s, 20.0)));
        text.draw(pm, &line, &st, dp(s, 10.0) as i32, ty, bar);
        return;
    }
    let each = bar.w / KEYS.len() as u32;
    for (i, (key, msg, _)) in KEYS.iter().enumerate() {
        let x = i as u32 * each;
        let cell = Rect {
            x,
            y: bar.y,
            w: each,
            h: bar.h,
        };
        if i > 0 {
            fill(
                pm,
                x,
                bar.y + dp(s, 6.0),
                dp(s, 1.0).max(1),
                bar.h - dp(s, 12.0),
                mix(bg, look.fg, 0.15),
            );
        }
        let ks = style(look, lay.px, look.accent);
        let kw = text.measure(key, &ks).0;
        let kx = x + dp(s, 8.0);
        text.draw(pm, key, &ks, kx as i32, ty, cell);
        let st = style(look, lay.px, look.fg);
        let label = text.ellipsize(tr(scene.lang, *msg), &st, each.saturating_sub(kw + dp(s, 20.0)));
        text.draw(pm, &label, &st, (kx + kw + dp(s, 6.0)) as i32, ty, cell);
    }
}

fn draw_dialog(pm: &mut Pixmap, text: &mut Text, look: &Look, lay: &Layout, d: &Dialog, lang: Lang) {
    let s = lay.s;
    // Dim what is behind.
    let full = Rect {
        x: 0,
        y: 0,
        w: lay.w,
        h: lay.h,
    };
    let mut shade = Paint::default();
    shade.set_color_rgba8(0, 0, 0, 90);
    if let Some(r) = tiny_skia::Rect::from_xywh(0.0, 0.0, lay.w as f32, lay.h as f32) {
        pm.fill_rect(r, &shade, Transform::identity(), None);
    }
    let pad = dp(s, 16.0);
    let w = lay.w.saturating_sub(dp(s, 40.0)).min(dp(s, 600.0));
    let inner = w - 2 * pad;
    let st = style(look, lay.px, look.fg);
    let muted = mix(look.fg, look.bg, 0.45);
    let mut lines: Vec<String> = text.wrap(&d.prompt, &st, inner, 3);
    let extra: Vec<String> = d
        .lines
        .iter()
        .take(8)
        .map(|l| text.ellipsize(l, &st, inner))
        .collect();
    let field_h = if d.input.is_some() {
        lay.lh + dp(s, 12.0)
    } else {
        0
    };
    let h = pad * 2
        + lay.lh * (lines.len() + extra.len()) as u32
        + field_h
        + dp(s, 10.0) * 2
        + line_height(lay.px * 0.86);
    let x = (lay.w - w) / 2;
    let y = lay.h.saturating_sub(h) / 3;
    fill(pm, x, y, w, h, look.bg);
    outline(pm, x, y, w, h, dp(s, 1.0).max(1), look.accent);
    fill(pm, x, y, w, dp(s, 3.0), look.accent);
    let mut ty = y + pad;
    for l in lines.drain(..) {
        text.draw(pm, &l, &st, (x + pad) as i32, ty as i32, full);
        ty += lay.lh;
    }
    for l in &extra {
        text.draw(
            pm,
            l,
            &style(look, lay.px, muted),
            (x + pad) as i32,
            ty as i32,
            full,
        );
        ty += lay.lh;
    }
    if let Some(input) = &d.input {
        ty += dp(s, 10.0);
        let fy = ty;
        fill(pm, x + pad, fy, inner, field_h, mix(look.bg, look.fg, 0.07));
        outline(
            pm,
            x + pad,
            fy,
            inner,
            field_h,
            dp(s, 1.0).max(1),
            mix(look.bg, look.fg, 0.25),
        );
        let fpad = dp(s, 8.0);
        // The end of a long line stays in view (the caret is there).
        let room = inner - 2 * fpad - dp(s, 2.0);
        let mut shown = input.as_str();
        while text.measure(shown, &st).0 > room && !shown.is_empty() {
            let cut = shown.char_indices().nth(1).map_or(shown.len(), |(i, _)| i);
            shown = &shown[cut..];
        }
        let clip = Rect {
            x: x + pad,
            y: fy,
            w: inner,
            h: field_h,
        };
        let tx = x + pad + fpad;
        let tyy = fy + (field_h - lay.lh) / 2;
        text.draw(pm, shown, &st, tx as i32, tyy as i32, clip);
        let cw = text.measure(shown, &st).0;
        fill(
            pm,
            tx + cw + dp(s, 1.0),
            tyy,
            dp(s, 1.5).max(1),
            lay.lh,
            look.accent,
        );
        ty += field_h;
    }
    ty += dp(s, 10.0);
    let small = lay.px * 0.86;
    text.draw(
        pm,
        tr_keys(d, lang),
        &style(look, small, muted),
        (x + pad) as i32,
        ty as i32,
        full,
    );
}

fn tr_keys(d: &Dialog, lang: Lang) -> &'static str {
    if d.action == crate::dialog::Action::Close {
        "Enter / Esc"
    } else {
        tr(lang, Msg::Keys)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hits() {
        let lay = Layout::new(1000, 600, 1.0, 14.0, &[0, 1]);
        assert_eq!(lay.panels.len(), 2);
        let p1 = lay.panels[1];
        assert_eq!(
            lay.hit(p1.x as i32 + 5, p1.rows_y as i32 + 1),
            Hit::Row { panel: 1, row: 0 }
        );
        assert_eq!(
            lay.hit(5, (lay.panels[0].rows_y + lay.row_h * 2 + 1) as i32),
            Hit::Row { panel: 0, row: 2 }
        );
        assert_eq!(lay.hit(5, 2), Hit::Panel(0));
        assert_eq!(lay.hit(1, lay.bar.y as i32 + 2), Hit::Key(Cmd::Copy));
        assert_eq!(lay.hit(999, lay.bar.y as i32 + 2), Hit::Key(Cmd::Quit));
        let one = Layout::new(1000, 600, 1.0, 14.0, &[1]);
        assert_eq!(one.panels[0].w, 1000);
        assert_eq!(one.hit(900, 2), Hit::Panel(1));
    }
}
