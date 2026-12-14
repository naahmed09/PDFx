//! Reading order. PDFs store glyphs in drawing order, so lines and columns are rebuilt
//! from positions: glyphs -> runs -> line fragments -> recursive column split.
use crate::model::{Rect, Word};

#[derive(Clone, Copy, Debug)]
pub struct Glyph {
    pub ch: char,
    pub rect: Rect,
}

/// Words on one baseline with no column-sized gap between them.
#[derive(Clone, Debug)]
pub struct Fragment {
    pub words: Vec<Word>,
    pub rect: Rect,
}

impl Fragment {
    pub fn text(&self) -> String {
        self.words.iter().map(|w| w.text.as_str()).collect::<Vec<_>>().join(" ")
    }
    fn absorb(&mut self, other: Fragment) {
        self.rect = self.rect.union(&other.rect);
        self.words.extend(other.words);
        self.words.sort_by(|a, b| a.rect.x0.total_cmp(&b.rect.x0));
    }
}

/// Fragments wider apart than this multiple of the line height are separate.
const SPLIT_GAP: f32 = 0.9;

fn same_line(a: &Rect, b: &Rect) -> bool {
    let overlap = a.y1.min(b.y1) - a.y0.max(b.y0);
    overlap > 0.5 * a.height().min(b.height())
}

pub fn fragments(glyphs: &[Glyph]) -> Vec<Fragment> {
    let mut runs: Vec<Fragment> = Vec::new();
    let mut run: Vec<Word> = Vec::new();
    let mut word = String::new();
    let mut word_rect: Option<Rect> = None;

    fn end_word(word: &mut String, rect: &mut Option<Rect>, run: &mut Vec<Word>) {
        if let Some(r) = rect.take() {
            run.push(Word { text: std::mem::take(word), rect: r });
        }
    }
    fn end_run(run: &mut Vec<Word>, runs: &mut Vec<Fragment>) {
        if let Some(rect) = run.iter().map(|w| w.rect).reduce(|a, b| a.union(&b)) {
            runs.push(Fragment { words: std::mem::take(run), rect });
        }
    }

    for g in glyphs {
        if g.ch == '\n' || g.ch == '\r' {
            end_word(&mut word, &mut word_rect, &mut run);
            end_run(&mut run, &mut runs);
            continue;
        }
        if g.ch.is_whitespace() || g.ch.is_control() {
            end_word(&mut word, &mut word_rect, &mut run);
            continue;
        }
        let prev = word_rect.or_else(|| run.last().map(|w| w.rect));
        if let Some(p) = prev {
            let h = p.height().max(g.rect.height()).max(1.0);
            let gap = g.rect.x0 - p.x1;
            if !same_line(&p, &g.rect) || gap > SPLIT_GAP * h || gap < -1.5 * h {
                end_word(&mut word, &mut word_rect, &mut run);
                end_run(&mut run, &mut runs);
            } else if gap > 0.2 * h {
                end_word(&mut word, &mut word_rect, &mut run);
            }
        }
        word.push(g.ch);
        word_rect = Some(word_rect.map_or(g.rect, |r| r.union(&g.rect)));
    }
    end_word(&mut word, &mut word_rect, &mut run);
    end_run(&mut run, &mut runs);
    merge_adjacent(runs)
}

/// Joins runs that touch on the same baseline (styles changes, out-of-order drawing).
fn merge_adjacent(mut runs: Vec<Fragment>) -> Vec<Fragment> {
    runs.sort_by(|a, b| a.rect.x0.total_cmp(&b.rect.x0));
    let mut out: Vec<Fragment> = Vec::new();
    // Bucket by vertical position so large pages stay near linear.
    let mut buckets: std::collections::HashMap<i32, Vec<usize>> = Default::default();
    for r in runs {
        let key = (r.rect.cy() / 4.0) as i32;
        let reach = (r.rect.height() / 4.0).ceil() as i32 + 1;
        let target = (key - reach..=key + reach)
            .filter_map(|k| buckets.get(&k))
            .flatten()
            .copied()
            .find(|&i| {
                let o = &out[i].rect;
                let h = o.height().min(r.rect.height()).max(1.0);
                let gap = r.rect.x0 - o.x1;
                same_line(o, &r.rect) && gap <= SPLIT_GAP * h && gap > -h
            });
        match target {
            Some(i) => out[i].absorb(r),
            None => {
                buckets.entry(key).or_default().push(out.len());
                out.push(r);
            }
        }
    }
    out
}

pub fn median_height(frags: &[Fragment]) -> f32 {
    median(frags.iter().map(|f| f.rect.height()).collect()).max(4.0)
}

fn median(mut v: Vec<f32>) -> f32 {
    if v.is_empty() {
        return 0.0;
    }
    v.sort_by(f32::total_cmp);
    v[v.len() / 2]
}

/// Finds an x interval that separates two text columns, if any.
fn find_gutter(frags: &[Fragment], h: f32) -> Option<(f32, f32)> {
    if frags.len() < 6 {
        return None;
    }
    let mut edges: Vec<f32> = frags.iter().flat_map(|f| [f.rect.x0, f.rect.x1]).collect();
    edges.sort_by(f32::total_cmp);
    edges.dedup();
    let mut starts: Vec<f32> = frags.iter().map(|f| f.rect.x0).collect();
    let mut ends: Vec<f32> = frags.iter().map(|f| f.rect.x1).collect();
    starts.sort_by(f32::total_cmp);
    ends.sort_by(f32::total_cmp);

    // Merge neighbouring low-coverage intervals into candidate gutters.
    let limit = (frags.len() as f32 * 0.35) as usize;
    let mut candidates: Vec<(f32, f32, usize)> = Vec::new();
    for w in edges.windows(2) {
        let mid = (w[0] + w[1]) / 2.0;
        let cover = starts.partition_point(|&s| s < mid) - ends.partition_point(|&e| e < mid);
        if cover > limit {
            continue;
        }
        match candidates.last_mut() {
            Some(c) if c.1 == w[0] && c.2 == cover => c.1 = w[1],
            _ => candidates.push((w[0], w[1], cover)),
        }
    }
    candidates.sort_by(|a, b| a.2.cmp(&b.2).then((b.1 - b.0).total_cmp(&(a.1 - a.0))));

    candidates.into_iter().take(12).find_map(|(a, b, _)| {
        if b - a < (0.6 * h).max(5.0) {
            return None;
        }
        let left: Vec<&Fragment> = frags.iter().filter(|f| f.rect.x1 <= a + 0.1).collect();
        let right: Vec<&Fragment> = frags.iter().filter(|f| f.rect.x0 >= b - 0.1).collect();
        if left.len() < 3 || right.len() < 3 {
            return None;
        }
        // Table cells are short; prose columns are wide.
        let wide = |s: &[&Fragment]| median(s.iter().map(|f| f.rect.width()).collect()) >= 8.0 * h;
        if !wide(&left) || !wide(&right) {
            return None;
        }
        let span = |s: &[&Fragment]| s.iter().map(|f| f.rect).reduce(|x, y| x.union(&y));
        let (l, r) = (span(&left)?, span(&right)?);
        (l.y1.min(r.y1) - l.y0.max(r.y0) > 2.0 * h).then_some((a, b))
    })
}

/// Splits fragments into blocks in reading order.
fn blocks(frags: Vec<Fragment>, h: f32, depth: u32, out: &mut Vec<Vec<Fragment>>) {
    if frags.is_empty() {
        return;
    }
    if depth < 8 {
        if let Some((a, b)) = find_gutter(&frags, h) {
            let (mut left, mut right, mut spanning) = (Vec::new(), Vec::new(), Vec::new());
            for f in frags {
                if f.rect.x1 <= a + 0.1 {
                    left.push(f);
                } else if f.rect.x0 >= b - 0.1 {
                    right.push(f);
                } else {
                    spanning.push(f);
                }
            }
            spanning.sort_by(|x, y| x.rect.cy().total_cmp(&y.rect.cy()));
            // Full-width lines divide the page into bands, each read column by column.
            let mut held: Vec<Fragment> = Vec::new();
            for s in spanning {
                let y = s.rect.cy();
                let (above_l, rest_l): (Vec<_>, Vec<_>) = left.into_iter().partition(|f| f.rect.cy() < y);
                let (above_r, rest_r): (Vec<_>, Vec<_>) = right.into_iter().partition(|f| f.rect.cy() < y);
                left = rest_l;
                right = rest_r;
                if !above_l.is_empty() || !above_r.is_empty() {
                    if !held.is_empty() {
                        out.push(std::mem::take(&mut held));
                    }
                    blocks(above_l, h, depth + 1, out);
                    blocks(above_r, h, depth + 1, out);
                }
                held.push(s);
            }
            if !held.is_empty() {
                out.push(held);
            }
            blocks(left, h, depth + 1, out);
            blocks(right, h, depth + 1, out);
            return;
        }
    }
    out.push(frags);
}

/// Groups fragments into visual rows, top to bottom, each sorted left to right.
pub fn rows(mut frags: Vec<Fragment>) -> Vec<Vec<Fragment>> {
    frags.sort_by(|a, b| a.rect.cy().total_cmp(&b.rect.cy()));
    let mut rows: Vec<Vec<Fragment>> = Vec::new();
    for f in frags {
        match rows.last_mut() {
            Some(row) if same_line(&row[0].rect, &f.rect) => row.push(f),
            _ => rows.push(vec![f]),
        }
    }
    for row in &mut rows {
        row.sort_by(|a, b| a.rect.x0.total_cmp(&b.rect.x0));
    }
    rows
}

/// Page text and words, both in reading order.
pub fn reading_order(glyphs: &[Glyph]) -> (String, Vec<Word>) {
    let frags = fragments(glyphs);
    let h = median_height(&frags);
    let mut ordered = Vec::new();
    blocks(frags, h, 0, &mut ordered);

    let mut text = String::new();
    let mut words = Vec::new();
    for block in ordered {
        if !text.is_empty() {
            text.push('\n');
        }
        let mut bottom: Option<f32> = None;
        for row in rows(block) {
            let top = row.iter().map(|f| f.rect.y0).fold(f32::MAX, f32::min);
            if bottom.is_some_and(|b| top - b > 0.8 * h) {
                text.push('\n');
            }
            bottom = Some(row.iter().map(|f| f.rect.y1).fold(f32::MIN, f32::max));
            let line: Vec<String> = row.iter().map(Fragment::text).collect();
            text.push_str(&line.join(" "));
            text.push('\n');
            words.extend(row.into_iter().flat_map(|f| f.words));
        }
    }
    (text.trim_end().to_string(), words)
}

#[cfg(test)]
mod tests {
    use super::*;

    pub fn line(text: &str, x: f32, y: f32) -> Vec<Glyph> {
        let mut g: Vec<Glyph> = text
            .chars()
            .enumerate()
            .map(|(i, ch)| Glyph { ch, rect: Rect::new(x + i as f32 * 5.0, y, x + i as f32 * 5.0 + 5.0, y + 10.0) })
            .collect();
        g.push(Glyph { ch: '\n', rect: Rect::default() });
        g
    }

    #[test]
    fn columns_are_read_one_after_the_other_under_a_full_width_title() {
        let mut g = line("A full width title that crosses the gutter of the page", 40.0, 20.0);
        // Drawn row by row, across both columns.
        for i in 0..6 {
            let y = 50.0 + i as f32 * 12.0 + if i >= 3 { 14.0 } else { 0.0 };
            g.extend(line(&format!("left column line number {i}"), 40.0, y));
            g.extend(line(&format!("right column line number {i}"), 200.0, y));
        }
        let (text, _) = reading_order(&g);
        let pos = |s: &str| text.find(s).unwrap_or_else(|| panic!("{s} missing from {text}"));
        assert!(pos("title") < pos("left column line number 0"));
        assert!(pos("left column line number 5") < pos("right column line number 0"));
    }

    #[test]
    fn words_split_on_gaps_and_single_column_stays_in_order() {
        let mut g = line("second line here", 40.0, 40.0);
        g.extend(line("first line here", 40.0, 20.0));
        let (text, words) = reading_order(&g);
        assert_eq!(text, "first line here\n\nsecond line here");
        assert_eq!(words.len(), 6);
    }
}
