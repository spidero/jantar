//! Comparing two files by their contents: byte by byte first, then text line by line
//! (shown side by side), other files as hex around the first difference.

use std::collections::HashMap;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

use jantar_config::Lang;

use crate::encoding::{Encoding, is_utf16};
use crate::select::{Originals, widen};

/// Text files up to this size are compared by lines.
const MAX_TEXT: u64 = 4 << 20;
/// Bytes shown of files compared as hex.
const HEX_WINDOW: usize = 64 << 10;
/// The most cells of the table that finds common lines; a larger piece without lines of
/// its own is shown as changed whole.
const MAX_CELLS: usize = 4_000_000;

#[derive(Debug)]
pub enum Outcome {
    Same,
    Differ(Box<Diff>),
}

/// What to say beside the two texts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Note {
    /// How many differences there are.
    Count,
    /// The texts are the same, only the ends of their lines differ.
    LineEnds,
    /// The texts are the same in two encodings.
    Encodings,
    /// Hex: where the first difference is (from 1).
    FirstByte(u64),
}

/// Both files side by side.
#[derive(Debug)]
pub struct Diff {
    pub names: [String; 2],
    pub lines: [Vec<String>; 2],
    /// The lines with tabs as the files have them (`lines` are shown).
    pub originals: [Originals; 2],
    pub rows: Vec<Row>,
    /// The first row of each difference.
    pub marks: Vec<usize>,
    pub note: Note,
    /// Lines are bytes: without numbers.
    pub hex: bool,
}

/// A row: the line of each file (its index), or nothing beside the other's.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Row {
    pub left: Option<usize>,
    pub right: Option<usize>,
    pub same: bool,
}

/// Compare two files; `Interrupted` when stopped.
pub fn compare(left: &Path, right: &Path, lang: Lang, stop: &AtomicBool) -> io::Result<Outcome> {
    let name = |p: &Path| {
        p.file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default()
    };
    let mut names = [name(left), name(right)];
    if names[0] == names[1] {
        names = [left.display().to_string(), right.display().to_string()];
    }
    let Some(first) = first_difference(left, right, stop)? else {
        return Ok(Outcome::Same);
    };
    let read = |p: &Path| -> io::Result<Option<Vec<u8>>> {
        let mut file = std::fs::File::open(p)?;
        if file.metadata()?.len() > MAX_TEXT {
            return Ok(None);
        }
        let mut data = Vec::new();
        (&mut file).take(MAX_TEXT).read_to_end(&mut data)?;
        let binary = !is_utf16(&data) && data.iter().take(8192).any(|&b| b == 0);
        Ok((!binary).then_some(data))
    };
    let (Some(a), Some(b)) = (read(left)?, read(right)?) else {
        return hex_around(left, right, first, names).map(|d| Outcome::Differ(Box::new(d)));
    };
    let [a, b] = [a, b].map(|d| Encoding::guess(&d, lang).decode(&d));
    let split = |t: &str| -> Vec<String> { t.lines().map(widen).collect() };
    let originals = [&a, &b].map(|t| {
        let tabs = t.lines().enumerate().filter(|(_, l)| l.contains('\t'));
        tabs.map(|(i, l)| (i, l.to_owned())).collect()
    });
    let (note, same) = if a == b {
        (Note::Encodings, true)
    } else if a.lines().eq(b.lines()) {
        (Note::LineEnds, true)
    } else {
        (Note::Count, false)
    };
    let lines = [split(&a), split(&b)];
    let rows = if same {
        (0..lines[0].len())
            .map(|i| Row {
                left: Some(i),
                right: Some(i),
                same: true,
            })
            .collect()
    } else {
        // Compared as they are, shown with tabs widened.
        let (a, b): (Vec<&str>, Vec<&str>) = (a.lines().collect(), b.lines().collect());
        side_by_side(&a, &b, stop)?
    };
    Ok(Outcome::Differ(Box::new(Diff {
        names,
        lines,
        originals,
        marks: marks(&rows),
        rows,
        note,
        hex: false,
    })))
}

/// The offset of the first byte that differs; `None` when the files are the same.
fn first_difference(left: &Path, right: &Path, stop: &AtomicBool) -> io::Result<Option<u64>> {
    const PIECE: u64 = 1 << 20;
    let (mut a, mut b) = (std::fs::File::open(left)?, std::fs::File::open(right)?);
    let (mut x, mut y) = (Vec::new(), Vec::new());
    let mut at = 0;
    loop {
        if stop.load(Ordering::Relaxed) {
            return Err(io::ErrorKind::Interrupted.into());
        }
        x.clear();
        y.clear();
        (&mut a).take(PIECE).read_to_end(&mut x)?;
        (&mut b).take(PIECE).read_to_end(&mut y)?;
        if x != y {
            let same = x.iter().zip(&y).take_while(|(p, q)| p == q).count();
            return Ok(Some(at + same as u64));
        }
        if x.is_empty() {
            return Ok(None);
        }
        at += x.len() as u64;
    }
}

/// 16 bytes a row, from a little before the first difference at `first`.
fn hex_around(left: &Path, right: &Path, first: u64, names: [String; 2]) -> io::Result<Diff> {
    let start = (first / 16).saturating_sub(4) * 16;
    let read = |p: &Path| -> io::Result<Vec<u8>> {
        let mut file = std::fs::File::open(p)?;
        file.seek(SeekFrom::Start(start))?;
        let mut data = Vec::new();
        file.take(HEX_WINDOW as u64).read_to_end(&mut data)?;
        Ok(data)
    };
    let (a, b) = (read(left)?, read(right)?);
    let lines = [&a, &b].map(|d| crate::viewer::hex(d, start));
    let rows: Vec<Row> = (0..lines[0].len().max(lines[1].len()))
        .map(|i| {
            let has = |side: usize| (i < lines[side].len()).then_some(i);
            Row {
                left: has(0),
                right: has(1),
                same: a.chunks(16).nth(i) == b.chunks(16).nth(i),
            }
        })
        .collect();
    Ok(Diff {
        names,
        lines,
        originals: Default::default(),
        marks: marks(&rows),
        rows,
        note: Note::FirstByte(first + 1),
        hex: true,
    })
}

fn marks(rows: &[Row]) -> Vec<usize> {
    (0..rows.len())
        .filter(|&i| !rows[i].same && (i == 0 || rows[i - 1].same))
        .collect()
}

/// The lines of both texts in rows: common ones side by side, changed ones beside what
/// they were changed to.
fn side_by_side(a: &[&str], b: &[&str], stop: &AtomicBool) -> io::Result<Vec<Row>> {
    let mut pairs = Vec::new();
    common(a, b, (0, 0), 0, stop, &mut pairs)?;
    let mut rows = Vec::with_capacity(a.len().max(b.len()));
    let (mut i, mut j) = (0, 0);
    for (x, y) in pairs.into_iter().chain([(a.len(), b.len())]) {
        while i < x || j < y {
            rows.push(Row {
                left: (i < x).then_some(i),
                right: (j < y).then_some(j),
                same: false,
            });
            i += usize::from(i < x);
            j += usize::from(j < y);
        }
        if x < a.len() && y < b.len() {
            rows.push(Row {
                left: Some(x),
                right: Some(y),
                same: true,
            });
            (i, j) = (x + 1, y + 1);
        }
    }
    Ok(rows)
}

/// Pairs of common lines in order, `at` being where `a` and `b` start in the whole
/// texts: the same start and end, then lines that are in each only once ("patience"),
/// and a table of the longest common part for what is left between them.
fn common(
    a: &[&str],
    b: &[&str],
    at: (usize, usize),
    depth: usize,
    stop: &AtomicBool,
    out: &mut Vec<(usize, usize)>,
) -> io::Result<()> {
    if stop.load(Ordering::Relaxed) {
        return Err(io::ErrorKind::Interrupted.into());
    }
    let start = a.iter().zip(b).take_while(|(x, y)| x == y).count();
    out.extend((0..start).map(|i| (at.0 + i, at.1 + i)));
    let (ra, rb) = (&a[start..], &b[start..]);
    let end = ra
        .iter()
        .rev()
        .zip(rb.iter().rev())
        .take_while(|(x, y)| x == y)
        .count();
    let (ma, mb) = (&ra[..ra.len() - end], &rb[..rb.len() - end]);
    let mid = (at.0 + start, at.1 + start);
    if !ma.is_empty() && !mb.is_empty() {
        let anchors = if depth < 32 { unique(ma, mb) } else { Vec::new() };
        if anchors.is_empty() {
            table(ma, mb, mid, out);
        } else {
            let (mut i, mut j) = (0, 0);
            for (x, y) in anchors {
                common(&ma[i..x], &mb[j..y], (mid.0 + i, mid.1 + j), depth + 1, stop, out)?;
                out.push((mid.0 + x, mid.1 + y));
                (i, j) = (x + 1, y + 1);
            }
            common(&ma[i..], &mb[j..], (mid.0 + i, mid.1 + j), depth + 1, stop, out)?;
        }
    }
    let tail = (mid.0 + ma.len(), mid.1 + mb.len());
    out.extend((0..end).map(|i| (tail.0 + i, tail.1 + i)));
    Ok(())
}

/// Lines found exactly once in each text, those of them that are in the same order.
fn unique(a: &[&str], b: &[&str]) -> Vec<(usize, usize)> {
    // For each line: how many times in a and b, and where.
    let mut seen: HashMap<&str, (usize, usize, usize, usize)> = HashMap::new();
    for (i, l) in a.iter().enumerate() {
        let e = seen.entry(l).or_default();
        (e.0, e.1) = (e.0 + 1, i);
    }
    for (j, l) in b.iter().enumerate() {
        if let Some(e) = seen.get_mut(l) {
            (e.2, e.3) = (e.2 + 1, j);
        }
    }
    let mut both: Vec<(usize, usize)> = seen
        .values()
        .filter(|e| e.0 == 1 && e.2 == 1)
        .map(|e| (e.1, e.3))
        .collect();
    both.sort_unstable();
    // The longest run rising in b: the ends of the best runs of each length, and what
    // comes before each pair.
    let mut ends: Vec<usize> = Vec::new();
    let mut before = vec![None; both.len()];
    for k in 0..both.len() {
        let n = ends.partition_point(|&e| both[e].1 < both[k].1);
        before[k] = n.checked_sub(1).map(|p| ends[p]);
        if n == ends.len() {
            ends.push(k);
        } else {
            ends[n] = k;
        }
    }
    let mut run = Vec::new();
    let mut k = ends.last().copied();
    while let Some(i) = k {
        run.push(both[i]);
        k = before[i];
    }
    run.reverse();
    run
}

/// The longest common part by the table of all pairs, when it is not too large.
fn table(a: &[&str], b: &[&str], at: (usize, usize), out: &mut Vec<(usize, usize)>) {
    let (n, m) = (a.len(), b.len());
    if n.saturating_mul(m) > MAX_CELLS {
        return;
    }
    let w = m + 1;
    let mut best = vec![0u32; (n + 1) * w];
    for i in (0..n).rev() {
        for j in (0..m).rev() {
            best[i * w + j] = if a[i] == b[j] {
                best[(i + 1) * w + j + 1] + 1
            } else {
                best[(i + 1) * w + j].max(best[i * w + j + 1])
            };
        }
    }
    let (mut i, mut j) = (0, 0);
    while i < n && j < m {
        if a[i] == b[j] {
            out.push((at.0 + i, at.1 + j));
            (i, j) = (i + 1, j + 1);
        } else if best[(i + 1) * w + j] >= best[i * w + j + 1] {
            i += 1;
        } else {
            j += 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn go(a: &[u8], b: &[u8]) -> Outcome {
        use std::sync::atomic::AtomicUsize;
        static N: AtomicUsize = AtomicUsize::new(0);
        let n = N.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("amber-compare-{}-{n}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("dir");
        let (x, y) = (dir.join("x"), dir.join("y"));
        std::fs::write(&x, a).expect("write");
        std::fs::write(&y, b).expect("write");
        let out = compare(&x, &y, Lang::Pl, &AtomicBool::new(false)).expect("compare");
        let _ = std::fs::remove_dir_all(&dir);
        out
    }

    fn differ(a: &[u8], b: &[u8]) -> Box<Diff> {
        match go(a, b) {
            Outcome::Differ(d) => d,
            Outcome::Same => panic!("the same"),
        }
    }

    /// Rows as text: " " common, "~" changed, "-" only left, "+" only right.
    fn shown(d: &Diff) -> Vec<String> {
        d.rows
            .iter()
            .map(|r| match (r.left, r.right) {
                (Some(i), Some(_)) if r.same => format!(" {}", d.lines[0][i]),
                (Some(i), Some(j)) => format!("~{}|{}", d.lines[0][i], d.lines[1][j]),
                (Some(i), None) => format!("-{}", d.lines[0][i]),
                (None, Some(j)) => format!("+{}", d.lines[1][j]),
                (None, None) => panic!("an empty row"),
            })
            .collect()
    }

    #[test]
    fn lines_side_by_side() {
        let d = differ(b"a\nb\nc\nd\ne\n", b"a\nc\nD\ne\nf\n");
        assert_eq!(shown(&d), [" a", "-b", " c", "~d|D", " e", "+f"]);
        assert_eq!(d.marks, [1, 3, 5]);
        assert_eq!(d.note, Note::Count);
        // Repeated lines have no anchors: the table finds them.
        let d = differ(b"x\nx\ny\nx\n", b"x\ny\nx\nx\n");
        assert_eq!(d.rows.iter().filter(|r| r.same).count(), 3);
        // A moved block keeps the rest together.
        let d = differ(b"1\n2\n3\n4\n5\n6\n", b"4\n1\n2\n3\n5\n6\n");
        assert_eq!(shown(&d), ["+4", " 1", " 2", " 3", "-4", " 5", " 6"]);
        assert_eq!(shown(&differ(b"", b"a\n")), ["+a"]);
    }

    #[test]
    fn the_same_text_in_other_bytes() {
        assert!(matches!(go(b"abc", b"abc"), Outcome::Same));
        assert_eq!(differ(b"a\r\nb\r\n", b"a\nb\n").note, Note::LineEnds);
        assert_eq!(differ(b"a\nb", b"a\nb\n").note, Note::LineEnds);
        let d = differ("żółw\n".as_bytes(), b"\xbf\xf3\xb3w\n");
        assert_eq!(d.note, Note::Encodings);
        assert_eq!(shown(&d), [" żółw"]);
        assert!(d.marks.is_empty());
    }

    #[test]
    fn other_files_as_hex() {
        let a = vec![0u8; 1000];
        let mut b = a.clone();
        b[500] = 7;
        b.push(1);
        let d = differ(&a, &b);
        assert_eq!(d.note, Note::FirstByte(501));
        assert!(d.hex);
        // 500 is in the row from 496; four rows are shown before it.
        assert_eq!(d.marks[0], 4);
        assert!(d.lines[0][0].starts_with("000001b0"), "{}", d.lines[0][0]);
        assert_eq!(d.marks.len(), 2, "and the byte at the end");
    }

    #[test]
    fn large_texts_quickly() {
        let line = |i: usize| format!("line {i}\n");
        let a: String = (0..50_000).map(line).collect();
        let b: String = (0..50_000).filter(|i| i % 1000 != 7).map(line).collect();
        let d = differ(a.as_bytes(), b.as_bytes());
        assert_eq!(d.marks.len(), 50);
    }
}
