//! A vertical context menu: items, separators, hover highlight, disabled items.
//!
//! Layout is in logical pixels and depends only on the theme's font size (and, for the
//! width, on the measured labels), so hit testing needs no fonts. Drawing takes the
//! buffer scale. Used for the desktop menu now; desktop icons and the panel reuse it.

use jantar_config::{Color, Theme};
use tiny_skia::{Paint, Pixmap, Rect as SkRect, Transform};

use crate::text::line_height;
use crate::{Rect, Style, Text};

/// One menu entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Item {
    Action {
        label: String,
        enabled: bool,
        /// Nesting level (a flattened submenu), drawn as indentation.
        depth: u8,
        /// A check mark (`Some(true)`), an empty check column (`Some(false)`), or none.
        check: Option<bool>,
        /// A key that does the same, shown dimmed at the right edge ("" = none).
        key: String,
    },
    Separator,
}

impl Item {
    pub fn action(label: impl Into<String>) -> Self {
        Item::Action {
            label: label.into(),
            enabled: true,
            depth: 0,
            check: None,
            key: String::new(),
        }
    }

    pub fn disabled(label: impl Into<String>) -> Self {
        Item::Action {
            label: label.into(),
            enabled: false,
            depth: 0,
            check: None,
            key: String::new(),
        }
    }

    /// The same item with `hint` (its key, e.g. "Ctrl+Shift+C") at the right edge.
    pub fn with_key(mut self, hint: impl Into<String>) -> Self {
        if let Item::Action { key, .. } = &mut self {
            *key = hint.into();
        }
        self
    }

    /// The same item indented `level` steps and with the check state `check`.
    pub fn nested(mut self, level: u8, mark: Option<bool>) -> Self {
        if let Item::Action { depth, check, .. } = &mut self {
            *depth = level;
            *check = mark;
        }
        self
    }

    /// Where the label starts (logical px from the menu's left edge).
    fn label_x(&self, checks: bool) -> u32 {
        let depth = match self {
            Item::Action { depth, .. } => u32::from(*depth),
            Item::Separator => 0,
        };
        PAD_X + depth * INDENT + if checks { CHECK_W } else { 0 }
    }

    fn is_enabled(&self) -> bool {
        matches!(self, Item::Action { enabled: true, .. })
    }
}

/// Space around the items (logical px).
const PAD_Y: u32 = 4;
/// Text inset from the menu's left and right edges.
const PAD_X: u32 = 14;
/// Indentation per nesting level and the check mark column (logical px).
const INDENT: u32 = 16;
const CHECK_W: u32 = 20;

/// Space above and below a label inside its row.
const ROW_PAD: u32 = 5;
/// Height of a separator row; the line is drawn in its middle.
const SEPARATOR: u32 = 9;
const MIN_WIDTH: u32 = 160;
/// Space between a label and its key (logical px).
const KEY_GAP: u32 = 32;
const BORDER: f32 = 1.0;

#[derive(Debug, Clone)]
pub struct Menu {
    items: Vec<Item>,
    hovered: Option<usize>,
}

/// Row of one item: top and height in logical pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Row {
    y: u32,
    h: u32,
}

impl Menu {
    pub fn new(items: Vec<Item>) -> Self {
        Self { items, hovered: None }
    }

    pub fn items(&self) -> &[Item] {
        &self.items
    }

    pub fn hovered(&self) -> Option<usize> {
        self.hovered
    }

    /// Highlight `index` (only enabled actions can be highlighted); true when it changed.
    pub fn set_hovered(&mut self, index: Option<usize>) -> bool {
        let index = index.filter(|&i| self.items.get(i).is_some_and(Item::is_enabled));
        let changed = index != self.hovered;
        self.hovered = index;
        changed
    }

    /// Rows of the items, top to bottom.
    fn rows(&self, theme: &Theme) -> impl Iterator<Item = Row> + '_ {
        let action = line_height(theme.font_size.get() as f32) + 2 * ROW_PAD;
        self.items.iter().scan(PAD_Y, move |y, item| {
            let h = match item {
                Item::Action { .. } => action,
                Item::Separator => SEPARATOR,
            };
            let row = Row { y: *y, h };
            *y += h;
            Some(row)
        })
    }

    /// Menu size in logical pixels.
    pub fn size(&self, text: &mut Text, theme: &Theme) -> (u32, u32) {
        let style = Style {
            font: &theme.font,
            px: theme.font_size.get() as f32,
            color: theme.foreground,
        };
        let checks = self.has_checks();
        let label_w = self
            .items
            .iter()
            .filter_map(|i| match i {
                Item::Action { label, key, .. } => {
                    let key_w = if key.is_empty() {
                        0
                    } else {
                        KEY_GAP + text.measure(key, &style).0
                    };
                    Some(i.label_x(checks) - PAD_X + text.measure(label, &style).0 + key_w)
                }
                Item::Separator => None,
            })
            .max()
            .unwrap_or(0);
        let height = self.rows(theme).last().map_or(0, |r| r.y + r.h) + PAD_Y;
        ((label_w + 2 * PAD_X).max(MIN_WIDTH), height)
    }

    /// Whether any item has a check column (then all labels leave room for it).
    fn has_checks(&self) -> bool {
        (self.items.iter()).any(|i| matches!(i, Item::Action { check: Some(_), .. }))
    }

    /// The enabled action under (`x`, `y`) (logical, relative to the menu), if any.
    pub fn item_at(&self, theme: &Theme, width: u32, x: f64, y: f64) -> Option<usize> {
        if x < 0.0 || x >= f64::from(width) || y < 0.0 {
            return None;
        }
        self.rows(theme)
            .position(|r| y >= f64::from(r.y) && y < f64::from(r.y + r.h))
            .filter(|&i| self.items[i].is_enabled())
    }

    /// Draw the whole menu into `pixmap` (device pixels, `scale` per logical pixel).
    pub fn draw(&self, text: &mut Text, theme: &Theme, pixmap: &mut Pixmap, scale: f32) {
        let (pw, ph) = (pixmap.width(), pixmap.height());
        let px = |v: u32| (v as f32 * scale).round() as u32;
        let bg = theme.background;
        pixmap.fill(tiny_skia::Color::from_rgba8(bg.r, bg.g, bg.b, 255));

        let font_px = theme.font_size.get() as f32 * scale;
        let line_h = line_height(font_px);
        let checks = self.has_checks();
        for (i, (item, row)) in self.items.iter().zip(self.rows(theme)).enumerate() {
            let (y0, y1) = (px(row.y), px(row.y + row.h).min(ph));
            match item {
                Item::Separator => {
                    let line = scale.round().max(1.0);
                    let y = ((y0 + y1) as f32 / 2.0 - line / 2.0).floor();
                    let inset = px(PAD_X / 2) as f32;
                    fill(
                        pixmap,
                        inset,
                        y,
                        pw as f32 - 2.0 * inset,
                        line,
                        with_alpha(theme.foreground, 50),
                    );
                }
                Item::Action {
                    label,
                    enabled,
                    check,
                    key,
                    ..
                } => {
                    let hovered = self.hovered == Some(i);
                    if hovered {
                        let inset = px(PAD_Y) as f32;
                        fill(
                            pixmap,
                            inset,
                            y0 as f32,
                            pw as f32 - 2.0 * inset,
                            (y1 - y0) as f32,
                            theme.accent,
                        );
                    }
                    let color = match (enabled, hovered) {
                        (_, true) => theme.on_accent(),
                        (true, false) => theme.foreground,
                        (false, false) => with_alpha(theme.foreground, 110),
                    };
                    let style = Style {
                        font: &theme.font,
                        px: font_px,
                        color,
                    };
                    let clip = Rect {
                        x: 0,
                        y: y0,
                        w: pw,
                        h: y1 - y0,
                    };
                    let ty = y0 as i32 + ((y1 - y0) as i32 - line_h as i32) / 2;
                    let x = px(item.label_x(checks)) as i32;
                    if *check == Some(true) {
                        text.draw(pixmap, "✓", &style, x - px(CHECK_W) as i32, ty, clip);
                    }
                    text.draw(pixmap, label, &style, x, ty, clip);
                    if !key.is_empty() {
                        let dim = Style {
                            color: with_alpha(color, if hovered { 200 } else { 130 }),
                            ..style
                        };
                        let kw = text.measure(key, &dim).0 as i32;
                        let kx = pw as i32 - px(PAD_X) as i32 - kw;
                        text.draw(pixmap, key, &dim, kx, ty, clip);
                    }
                }
            }
        }

        // Border on top of everything.
        let b = (BORDER * scale).round().max(1.0);
        let (w, h) = (pw as f32, ph as f32);
        let border = with_alpha(theme.accent, 160);
        fill(pixmap, 0.0, 0.0, w, b, border);
        fill(pixmap, 0.0, h - b, w, b, border);
        fill(pixmap, 0.0, 0.0, b, h, border);
        fill(pixmap, w - b, 0.0, b, h, border);
    }
}

fn with_alpha(c: Color, a: u8) -> Color {
    Color { a, ..c }
}

fn fill(pixmap: &mut Pixmap, x: f32, y: f32, w: f32, h: f32, color: Color) {
    if let Some(rect) = SkRect::from_xywh(x, y, w, h) {
        let mut paint = Paint::default();
        paint.set_color_rgba8(color.r, color.g, color.b, color.a);
        pixmap.fill_rect(rect, &paint, Transform::identity(), None);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn menu() -> Menu {
        Menu::new(vec![
            Item::action("Next"),
            Item::Separator,
            Item::disabled("Settings"),
            Item::action("About"),
        ])
    }

    #[test]
    fn rows_stack_from_the_top_padding() {
        let theme = Theme::default(); // font 14 -> line 18 -> action row 28
        let m = menu();
        let rows: Vec<Row> = m.rows(&theme).collect();
        assert_eq!(
            rows,
            vec![
                Row { y: 4, h: 28 },
                Row { y: 32, h: 9 },
                Row { y: 41, h: 28 },
                Row { y: 69, h: 28 },
            ]
        );
    }

    #[test]
    fn hit_testing_skips_separators_disabled_and_outside() {
        let theme = Theme::default();
        let m = menu();
        assert_eq!(m.item_at(&theme, 160, 10.0, 5.0), Some(0));
        assert_eq!(m.item_at(&theme, 160, 10.0, 35.0), None); // separator
        assert_eq!(m.item_at(&theme, 160, 10.0, 50.0), None); // disabled
        assert_eq!(m.item_at(&theme, 160, 10.0, 70.0), Some(3));
        assert_eq!(m.item_at(&theme, 160, 10.0, 2.0), None); // top padding
        assert_eq!(m.item_at(&theme, 160, 160.0, 5.0), None); // right of the menu
        assert_eq!(m.item_at(&theme, 160, -1.0, 5.0), None);
    }

    #[test]
    fn only_enabled_actions_can_be_hovered() {
        let mut m = menu();
        assert!(m.set_hovered(Some(0)));
        assert!(!m.set_hovered(Some(0)));
        assert!(m.set_hovered(Some(2))); // disabled -> no highlight
        assert_eq!(m.hovered(), None);
        assert!(!m.set_hovered(Some(1)));
        assert!(!m.set_hovered(Some(99)));
    }
}
