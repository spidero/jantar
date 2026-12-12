//! The tab bar above the terminal, shown while a window has more than one tab.
//!
//! Tabs share the width (up to a maximum each), the active one is a rounded tab in the
//! terminal's own background that flows into the text area below, with an accent line;
//! the others sit on a slightly lighter bar. A close button shows on the active and the
//! hovered tab, a "+" after the last one opens a new tab.

use alacritty_terminal::vte::ansi::{NamedColor, Rgb};

use crate::font::Font;
use crate::palette::{Palette, mix};
use crate::render::{self, Frame};

/// Widest tab, in cells.
const MAX_TAB_CELLS: u32 = 28;

/// What is under the pointer on the bar.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Hit {
    Tab(usize),
    Close(usize),
    New,
    Empty,
}

/// Positions on the bar, physical pixels.
pub struct Layout {
    pub height: u32,
    /// Left edge and width of each tab.
    pub tabs: Vec<(i32, u32)>,
    pub plus: (i32, u32),
    /// Top edge of the bar in the frame (0, or above the quake terminal's lower edge).
    pub y: i32,
    /// Top of the tabs, from the bar's top (they stand on the bottom of the bar).
    top: i32,
    scale: u32,
    cell_w: u32,
}

/// Bar height for `font`.
pub fn height(font: &Font) -> u32 {
    (font.cell_h as f32 * 1.7).round() as u32
}

pub fn layout(width: u32, count: usize, font: &Font, scale: u32, y: i32) -> Layout {
    let height = height(font);
    let margin = 6 * scale;
    let plus_w = height;
    let avail = width.saturating_sub(2 * margin + plus_w);
    let n = count.max(1) as u32;
    let w = (avail / n).min(MAX_TAB_CELLS * font.cell_w).max(1);
    let tabs = (0..n).map(|i| ((margin + i * w) as i32, w)).collect();
    let plus = ((margin + n * w) as i32, plus_w);
    Layout {
        height,
        tabs,
        plus,
        y,
        top: (5 * scale) as i32,
        scale,
        cell_w: font.cell_w,
    }
}

impl Layout {
    /// The tab under `x`, for dragging (clamped to the first and last tab).
    pub fn slot(&self, x: i32) -> usize {
        let last = self.tabs.len().saturating_sub(1);
        self.tabs
            .iter()
            .position(|&(tx, w)| x < tx + w as i32)
            .unwrap_or(last)
            .min(last)
    }

    fn close_box(&self, i: usize) -> (i32, i32) {
        let (x, w) = self.tabs[i];
        let right = x + w as i32 - (8 * self.scale) as i32;
        (right - (self.cell_w as i32 * 2), right)
    }

    pub fn hit(&self, x: i32, y: i32) -> Hit {
        let y = y - self.y;
        if y < 0 || y >= self.height as i32 {
            return Hit::Empty;
        }
        for (i, &(tx, w)) in self.tabs.iter().enumerate() {
            if x >= tx && x < tx + w as i32 {
                let (cx0, cx1) = self.close_box(i);
                return if x >= cx0 && x < cx1 && y >= self.top {
                    Hit::Close(i)
                } else {
                    Hit::Tab(i)
                };
            }
        }
        let (px, pw) = self.plus;
        if x >= px && x < px + pw as i32 {
            Hit::New
        } else {
            Hit::Empty
        }
    }
}

/// One tab as the bar shows it.
pub struct TabView<'a> {
    pub title: &'a str,
    /// The name being typed for this tab (drawn with a cursor in place of the title).
    pub editing: Option<&'a str>,
    /// The bell rang in the background.
    pub bell: bool,
}

pub struct Colors {
    bar: Rgb,
    hover: Rgb,
    active: Rgb,
    text: Rgb,
    dim: Rgb,
    accent: Rgb,
}

impl Colors {
    pub fn new(palette: &Palette) -> Self {
        let fg = palette.get(NamedColor::Foreground as usize);
        let bg = palette.get(NamedColor::Background as usize);
        let accent = palette.get(NamedColor::Cursor as usize);
        match palette.border {
            // The retro frame: tabs cut into the border.
            Some(border) => Self {
                bar: border,
                hover: mix(bg, border, 0.3),
                active: bg,
                text: fg,
                dim: bg,
                accent: fg,
            },
            None => Self {
                bar: mix(fg, bg, 0.07),
                hover: mix(fg, bg, 0.14),
                active: bg,
                text: fg,
                dim: mix(fg, bg, 0.6),
                accent,
            },
        }
    }
}

/// The pointer is on tab `i` (or its close button).
fn on_tab(hover: Option<Hit>, i: usize) -> bool {
    matches!(hover, Some(Hit::Tab(j) | Hit::Close(j)) if j == i)
}

/// Draw the bar into `layout.height` rows of `frame` from `layout.y`.
#[allow(clippy::too_many_arguments)]
pub fn draw(
    frame: &mut Frame,
    font: &mut Font,
    layout: &Layout,
    tabs: &[TabView],
    active: usize,
    hover: Option<Hit>,
    colors: &Colors,
    alpha: u8,
) {
    let s = layout.scale;
    let h = layout.height;
    render::fill(frame, 0, layout.y, frame.width, h, colors.bar, alpha);
    let tab_h = h - layout.top as u32;
    // Tabs' top edge in the frame.
    let top = layout.y + layout.top;
    let text_y = top + (tab_h as i32 - font.cell_h as i32) / 2;
    let gap = 2 * s;
    for (i, (view, &(x, w))) in tabs.iter().zip(&layout.tabs).enumerate() {
        let hovered = on_tab(hover, i);
        let is_active = i == active;
        let (bx, bw) = (x + gap as i32 / 2, w.saturating_sub(gap));
        if is_active {
            render::fill_rounded_top(frame, bx, top, bw, tab_h, 7 * s, colors.active, alpha);
            // Accent line along the top, inside the rounded corners.
            render::fill(
                frame,
                bx + (6 * s) as i32,
                top,
                bw.saturating_sub(12 * s),
                2 * s,
                colors.accent,
                255,
            );
        } else if hovered {
            render::fill_rounded_top(frame, bx, top, bw, tab_h, 7 * s, colors.hover, alpha);
        } else {
            // A thin separator after an inactive tab, unless the next one stands out.
            let next_plain = i + 1 < tabs.len() && i + 1 != active && !on_tab(hover, i + 1);
            if next_plain {
                let sy = top + (tab_h / 4) as i32;
                render::fill(
                    frame,
                    x + w as i32 - (s / 2) as i32,
                    sy,
                    s.max(1),
                    tab_h / 2,
                    colors.hover,
                    255,
                );
            }
        }
        let show_close = is_active || hovered;
        let (cx0, _) = layout.close_box(i);
        let mut tx = bx + (10 * s) as i32;
        if view.bell && !is_active {
            render::draw_text(frame, font, "●", tx, text_y, cx0, colors.accent, false);
            tx += font.cell_w as i32 * 2;
        }
        let typed;
        let title = match view.editing {
            Some(name) => {
                typed = format!("{name}▏");
                typed.as_str()
            }
            None if view.title.is_empty() => "jantar-term",
            None => view.title,
        };
        let color = if is_active { colors.text } else { colors.dim };
        let limit = if show_close {
            cx0
        } else {
            bx + bw as i32 - (8 * s) as i32
        };
        if view.editing.is_some() {
            // The field being typed into: a frame in the accent color around the text.
            let fh = font.cell_h + 4 * s;
            let fy = text_y - (2 * s) as i32;
            let fx = tx - (4 * s) as i32;
            let fw = (limit - fx).max(0) as u32;
            render::fill(frame, fx, fy, fw, s.max(1), colors.accent, 255);
            render::fill(
                frame,
                fx,
                fy + fh as i32 - s.max(1) as i32,
                fw,
                s.max(1),
                colors.accent,
                255,
            );
            render::fill(frame, fx, fy, s.max(1), fh, colors.accent, 255);
            render::fill(
                frame,
                fx + fw as i32 - s.max(1) as i32,
                fy,
                s.max(1),
                fh,
                colors.accent,
                255,
            );
        }
        render::draw_text(frame, font, title, tx, text_y, limit, color, is_active);
        if show_close {
            let close_hover = hover == Some(Hit::Close(i));
            let c = if close_hover { colors.accent } else { colors.dim };
            let cx = cx0 + (font.cell_w as i32) / 2;
            render::draw_text(
                frame,
                font,
                "×",
                cx,
                text_y,
                cx + font.cell_w as i32 * 2,
                c,
                close_hover,
            );
        }
    }
    let (px, pw) = layout.plus;
    let plus_hover = hover == Some(Hit::New);
    if plus_hover {
        let inset = (4 * s) as i32;
        render::fill_rounded_top(
            frame,
            px + inset,
            top + inset / 2,
            pw.saturating_sub(2 * inset as u32),
            tab_h.saturating_sub(inset as u32),
            6 * s,
            colors.hover,
            alpha,
        );
    }
    let c = if plus_hover { colors.text } else { colors.dim };
    let cx = px + (pw as i32 - font.cell_w as i32) / 2;
    render::draw_text(
        frame,
        font,
        "+",
        cx,
        text_y,
        cx + font.cell_w as i32 * 2,
        c,
        plus_hover,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bar(count: usize) -> Layout {
        Layout {
            height: 30,
            tabs: (0..count as i32).map(|i| (6 + i * 100, 100)).collect(),
            plus: (6 + count as i32 * 100, 30),
            y: 0,
            top: 5,
            scale: 1,
            cell_w: 8,
        }
    }

    #[test]
    fn the_pointer_finds_tabs_and_buttons() {
        let b = bar(3);
        assert_eq!(b.hit(10, 15), Hit::Tab(0));
        assert_eq!(b.hit(150, 15), Hit::Tab(1));
        // The close button sits at the right end of a tab.
        assert_eq!(b.hit(6 + 100 - 8 - 4, 15), Hit::Close(0));
        assert_eq!(b.hit(310, 15), Hit::New);
        assert_eq!(b.hit(600, 15), Hit::Empty);
        assert_eq!(b.hit(10, 40), Hit::Empty);
        // Dragging past the ends stays on the first / last tab.
        assert_eq!(b.slot(0), 0);
        assert_eq!(b.slot(250), 2);
        assert_eq!(b.slot(2000), 2);
    }
}
