//! One-dimensional layout along the panel's main axis.

/// How much main-axis space a widget wants, in logical pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Size {
    Fixed(u32),
    /// Takes an equal share of the leftover space (e.g. a spacer).
    Flex,
}

/// Place widgets along an axis of length `total` with `padding` at both ends and `spacing`
/// between widgets. Returns `(start, length)` for each widget. Fixed widgets that do not
/// fit are given length 0; flexible widgets share whatever is left.
pub fn layout(sizes: &[Size], total: u32, padding: u32, spacing: u32) -> Vec<(u32, u32)> {
    if sizes.is_empty() {
        return Vec::new();
    }
    let gaps = spacing.saturating_mul(sizes.len() as u32 - 1);
    let available = total.saturating_sub(2 * padding).saturating_sub(gaps);
    let fixed: u32 = sizes
        .iter()
        .map(|s| match s {
            Size::Fixed(n) => *n,
            Size::Flex => 0,
        })
        .sum();
    let flex_count = sizes.iter().filter(|s| **s == Size::Flex).count() as u32;
    let leftover = available.saturating_sub(fixed);
    let share = leftover.checked_div(flex_count).unwrap_or(0);
    let mut extra = leftover.checked_rem(flex_count).unwrap_or(0);

    let mut pos = padding;
    let end = total.saturating_sub(padding);
    sizes
        .iter()
        .map(|s| {
            let want = match s {
                Size::Fixed(n) => *n,
                Size::Flex => {
                    let e = u32::from(extra > 0);
                    extra = extra.saturating_sub(1);
                    share + e
                }
            };
            let len = want.min(end.saturating_sub(pos));
            let slot = (pos, len);
            pos = pos.saturating_add(len).saturating_add(spacing);
            slot
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use Size::{Fixed, Flex};

    #[test]
    fn empty() {
        assert!(layout(&[], 100, 4, 4).is_empty());
    }

    #[test]
    fn fixed_only_packs_from_start() {
        assert_eq!(
            layout(&[Fixed(10), Fixed(20)], 100, 5, 2),
            vec![(5, 10), (17, 20)]
        );
    }

    #[test]
    fn spacer_pushes_to_end() {
        // [launcher][     spacer     ][clock]
        let r = layout(&[Fixed(30), Flex, Fixed(40)], 200, 0, 0);
        assert_eq!(r, vec![(0, 30), (30, 130), (160, 40)]);
    }

    #[test]
    fn two_flex_share_leftover() {
        let r = layout(&[Flex, Fixed(10), Flex], 21, 0, 0);
        assert_eq!(r, vec![(0, 6), (6, 10), (16, 5)]);
    }

    #[test]
    fn overflow_is_clipped() {
        let r = layout(&[Fixed(60), Fixed(60)], 100, 0, 0);
        assert_eq!(r, vec![(0, 60), (60, 40)]);
    }
}
