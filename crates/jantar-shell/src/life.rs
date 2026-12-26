//! Conway's Game of Life for the screensaver (`animation = "life"`): the cells and their
//! picture; the surface it is shown on belongs to `screensaver`.
//!
//! The board wraps around at its edges. A cell is not only on or off in the picture: it
//! lights up when born, settles, and fades over a few generations after its death. When
//! the board only repeats itself, or after some minutes, it starts afresh, so it never
//! stands still for long (nothing burns into a screen).

use std::collections::VecDeque;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::time::Duration;

use jantar_config::Color;
use tiny_skia::{Pixmap, PremultipliedColorU8};

use crate::render;

/// How often a generation follows the one before.
pub const GENERATION: Duration = Duration::from_millis(300);
/// Side of a cell in the picture; the compositor enlarges it to the size on the screen.
pub const CELL_PX: u32 = 10;
/// One cell in so many is alive at the start.
const SPARSE: u32 = 4;
/// A board like one of the last so many repeats itself (30: blinkers, pulsars and
/// pentadecathlons together).
const REMEMBER: usize = 30;
/// Generations until it starts afresh anyway (7.5 minutes).
const MAX_AGE: u32 = 1500;

/// What a cell looks like: `EMPTY`, fading, settled or just born.
const EMPTY: u8 = 0;
const SETTLED: u8 = 4;
const BORN: u8 = 5;
const LOOKS: usize = 6;

/// The next number of a xorshift generator (`seed` is never 0).
pub fn random(seed: &mut u32) -> u32 {
    *seed ^= *seed << 13;
    *seed ^= *seed >> 17;
    *seed ^= *seed << 5;
    *seed
}

pub struct Board {
    w: usize,
    h: usize,
    alive: Vec<bool>,
    next: Vec<bool>,
    look: Vec<u8>,
    /// Hashes of the last boards.
    seen: VecDeque<u64>,
    age: u32,
}

impl Board {
    /// A board `w` x `h` cells large, at least 3 x 3, with random cells.
    pub fn new(w: u32, h: u32, seed: &mut u32) -> Self {
        let (w, h) = (w.max(3) as usize, h.max(3) as usize);
        let mut board = Self {
            w,
            h,
            alive: vec![false; w * h],
            next: vec![false; w * h],
            look: vec![EMPTY; w * h],
            seen: VecDeque::with_capacity(REMEMBER),
            age: 0,
        };
        board.restart(seed);
        board
    }

    /// Random cells; those of the old board fade away.
    fn restart(&mut self, seed: &mut u32) {
        // The high bits: the low ones of a xorshift are weaker.
        self.alive
            .fill_with(|| (random(seed) >> 16).is_multiple_of(SPARSE));
        self.seen.clear();
        self.age = 0;
        self.age_looks();
    }

    /// The next generation.
    pub fn step(&mut self, seed: &mut u32) {
        self.evolve();
        self.age += 1;
        let mut hasher = DefaultHasher::new();
        self.alive.hash(&mut hasher);
        let hash = hasher.finish();
        if self.age >= MAX_AGE || self.seen.contains(&hash) {
            self.restart(seed);
            return;
        }
        if self.seen.len() == REMEMBER {
            self.seen.pop_front();
        }
        self.seen.push_back(hash);
        self.age_looks();
    }

    /// Conway's rule: born with 3 neighbours, alive on with 2 or 3.
    fn evolve(&mut self) {
        let (w, h) = (self.w, self.h);
        for y in 0..h {
            let rows = [(y + h - 1) % h * w, y * w, (y + 1) % h * w];
            for x in 0..w {
                let cols = [(x + w - 1) % w, x, (x + 1) % w];
                let around: u8 = rows
                    .iter()
                    .flat_map(|r| cols.iter().map(move |c| r + c))
                    .map(|i| u8::from(self.alive[i]))
                    .sum();
                let i = y * w + x;
                // The cell itself is counted too.
                self.next[i] = around == 3 || (around == 4 && self.alive[i]);
            }
        }
        std::mem::swap(&mut self.alive, &mut self.next);
    }

    fn age_looks(&mut self) {
        for (look, alive) in self.look.iter_mut().zip(&self.alive) {
            *look = match (*alive, *look) {
                (true, SETTLED | BORN) => SETTLED,
                (true, _) => BORN,
                (false, l) => l.min(SETTLED).saturating_sub(1),
            };
        }
    }
}

/// The board's picture, `CELL_PX` pixels per cell; only cells that changed are drawn.
pub struct Picture {
    pm: Pixmap,
    drawn: Vec<u8>,
    sprites: Vec<Pixmap>,
}

impl Picture {
    /// For `board`: cells in `born` when new, `settled` later, `fading` after their death.
    pub fn new(board: &Board, born: Color, settled: Color, fading: Color) -> Option<Self> {
        let mut looks = [None; LOOKS];
        for (l, a) in [(1, 18), (2, 38), (3, 66)] {
            looks[l] = Some(Color { a, ..fading });
        }
        looks[usize::from(SETTLED)] = Some(Color { a: 120, ..settled });
        looks[usize::from(BORN)] = Some(Color { a: 150, ..born });
        Some(Self {
            pm: Pixmap::new(board.w as u32 * CELL_PX, board.h as u32 * CELL_PX)?,
            drawn: vec![EMPTY; board.look.len()],
            sprites: looks.into_iter().map(sprite).collect::<Option<_>>()?,
        })
    }

    /// Bring the picture up to date with `board`.
    pub fn update(&mut self, board: &Board) -> &Pixmap {
        let side = CELL_PX as usize;
        let stride = self.pm.width() as usize;
        let pixels = self.pm.pixels_mut();
        for (i, (drawn, look)) in self.drawn.iter_mut().zip(&board.look).enumerate() {
            if drawn == look {
                continue;
            }
            *drawn = *look;
            let sprite: &[PremultipliedColorU8] = self.sprites[usize::from(*look)].pixels();
            let corner = (i / board.w * stride + i % board.w) * side;
            for (row, line) in sprite.chunks_exact(side).enumerate() {
                let at = corner + row * stride;
                pixels[at..at + side].copy_from_slice(line);
            }
        }
        &self.pm
    }
}

/// One cell: a rounded square with a gap around it.
fn sprite(color: Option<Color>) -> Option<Pixmap> {
    let mut pm = Pixmap::new(CELL_PX, CELL_PX)?;
    if let Some(color) = color {
        let side = CELL_PX as f32 - 2.0;
        render::fill_rounded(&mut pm, 1.0, 1.0, side, side, 2.5, color);
    }
    Some(pm)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn board(w: usize, h: usize, cells: &[(usize, usize)]) -> Board {
        let mut b = Board::new(w as u32, h as u32, &mut 1);
        b.alive.fill(false);
        b.look.fill(EMPTY);
        for (x, y) in cells {
            b.alive[y * w + x] = true;
        }
        b.age_looks();
        b
    }

    fn cells(b: &Board) -> Vec<(usize, usize)> {
        (0..b.alive.len())
            .filter(|i| b.alive[*i])
            .map(|i| (i % b.w, i / b.w))
            .collect()
    }

    #[test]
    fn a_blinker_turns() {
        let mut b = board(5, 5, &[(1, 2), (2, 2), (3, 2)]);
        b.evolve();
        assert_eq!(cells(&b), [(2, 1), (2, 2), (2, 3)]);
        b.evolve();
        assert_eq!(cells(&b), [(1, 2), (2, 2), (3, 2)]);
    }

    #[test]
    fn a_glider_comes_back_over_the_edges() {
        let start = [(1, 0), (2, 1), (0, 2), (1, 2), (2, 2)];
        let mut b = board(8, 8, &start);
        // One cell to the right and down every 4 generations.
        for _ in 0..4 * 8 {
            b.evolve();
        }
        assert_eq!(cells(&b), start);
    }

    #[test]
    fn a_board_that_repeats_itself_starts_afresh() {
        // A still block, then a blinker.
        for start in [&[(1, 1), (2, 1), (1, 2), (2, 2)][..], &[(4, 5), (5, 5), (6, 5)]] {
            let mut b = board(20, 20, start);
            let mut seed = 7;
            for _ in 0..4 {
                b.step(&mut seed);
            }
            assert!(cells(&b).len() > 20);
        }
    }

    #[test]
    fn cells_light_up_settle_and_fade() {
        let mut b = board(5, 5, &[(1, 2), (2, 2), (3, 2)]);
        let look = |b: &Board, x: usize, y: usize| b.look[y * 5 + x];
        assert_eq!(look(&b, 2, 2), BORN);
        b.evolve();
        b.age_looks();
        assert_eq!((look(&b, 2, 2), look(&b, 2, 1)), (SETTLED, BORN));
        // Dead now: fades to nothing.
        assert_eq!(look(&b, 1, 2), SETTLED - 1);
        b.alive.fill(false);
        for _ in 0..SETTLED {
            b.age_looks();
        }
        assert!(b.look.iter().all(|l| *l == EMPTY));
    }

    #[test]
    fn the_picture_follows_the_board() {
        let mut b = board(5, 4, &[(3, 2)]);
        let c = Color::rgb(255, 200, 100);
        let mut p = Picture::new(&b, c, c, c).expect("picture");
        let middle = |pm: &Pixmap, x: u32, y: u32| {
            let at = |c| c * CELL_PX + CELL_PX / 2;
            pm.pixel(at(x), at(y)).expect("pixel").alpha()
        };
        let pm = p.update(&b);
        assert_eq!((pm.width(), pm.height()), (5 * CELL_PX, 4 * CELL_PX));
        assert_eq!((middle(pm, 3, 2), middle(pm, 2, 2)), (150, 0));
        b.look.fill(EMPTY);
        assert_eq!(middle(p.update(&b), 3, 2), 0);
    }
}
