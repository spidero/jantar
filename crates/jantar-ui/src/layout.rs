//! One-dimensional layout along the panel's main axis.

/// How much main-axis space a widget wants, in logical pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Size {
    Fixed(u32),
    /// Up to this much, less when space is short (e.g. the window list); served before
    /// flexible widgets.
    UpTo(u32),
    /// Takes an equal share of the leftover space (e.g. a spacer).
    Flex,
}

/// Place widgets along an axis of length `total` with `padding` at both ends and `spacing`
/// between widgets. Returns `(start, length)` for each widget. Fixed widgets that do not
/// fit are given length 0; `UpTo` widgets get what they ask for or a proportional part
/// of what fixed ones leave; flexible widgets share whatever is left then.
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
            Size::UpTo(_) | Size::Flex => 0,
        })
        .sum();
    let after_fixed = available.saturating_sub(fixed);
    let up_total: u64 = sizes
        .iter()
        .map(|s| match s {
            Size::UpTo(n) => u64::from(*n),
            _ => 0,
        })
        .sum();
    // Each UpTo widget's length: all it asks for, or its share when they ask too much.
    let up_len = |n: u32| -> u32 {
        if up_total <= u64::from(after_fixed) {
            n
        } else {
            (u64::from(n) * u64::from(after_fixed) / up_total) as u32
        }
    };
    let up_used: u32 = sizes
        .iter()
        .map(|s| match s {
            Size::UpTo(n) => up_len(*n),
            _ => 0,
        })
        .sum();
    let flex_count = sizes.iter().filter(|s| **s == Size::Flex).count() as u32;
    let leftover = after_fixed.saturating_sub(up_used);
    let share = leftover.checked_div(flex_count).unwrap_or(0);
    let mut extra = leftover.checked_rem(flex_count).unwrap_or(0);

    let mut pos = padding;
    let end = total.saturating_sub(padding);
    sizes
        .iter()
        .map(|s| {
            let want = match s {
                Size::Fixed(n) => *n,
                Size::UpTo(n) => up_len(*n),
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
    fn up_to_shrinks_before_fixed_and_before_flex_gets_space() {
        use Size::UpTo;
        // Enough room: the window list gets its 60, the spacer the rest.
        let r = layout(&[Fixed(30), UpTo(60), Flex, Fixed(40)], 200, 0, 0);
        assert_eq!(r, vec![(0, 30), (30, 60), (90, 70), (160, 40)]);
        // Too little: it takes all that is left, the spacer nothing.
        let r = layout(&[Fixed(30), UpTo(500), Flex, Fixed(40)], 200, 0, 0);
        assert_eq!(r, vec![(0, 30), (30, 130), (160, 0), (160, 40)]);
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
