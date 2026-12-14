//! Table detection: ruled grids from drawn lines, and borderless tables from text alignment.
use crate::layout::{fragments, median_height, rows, Fragment, Glyph};
use crate::model::{Rect, Table, Word};

#[derive(Clone, Copy, Debug)]
pub struct Line {
    pub x0: f32,
    pub y0: f32,
    pub x1: f32,
    pub y1: f32,
}

const SNAP: f32 = 2.5;

/// Sorted positions with near-duplicates merged.
fn cluster(mut v: Vec<f32>) -> Vec<f32> {
    v.sort_by(f32::total_cmp);
    let mut out: Vec<f32> = Vec::new();
    for x in v {
        if out.last().is_none_or(|l| x - l > SNAP) {
            out.push(x);
        }
    }
    out
}

fn ruled(lines: &[Line], words: &[Word], page: u32) -> Vec<Table> {
    // Pages with huge amounts of line art are drawings, not tables.
    if lines.len() > 4000 {
        return Vec::new();
    }
    let h: Vec<&Line> = lines.iter().filter(|l| (l.y1 - l.y0).abs() < 1.0 && (l.x1 - l.x0).abs() > 8.0).collect();
    let v: Vec<&Line> = lines.iter().filter(|l| (l.x1 - l.x0).abs() < 1.0 && (l.y1 - l.y0).abs() > 6.0).collect();
    let all: Vec<Rect> = h.iter().chain(v.iter()).map(|l| Rect::new(l.x0, l.y0, l.x1, l.y1)).collect();

    // Connected components of touching lines.
    let mut parent: Vec<usize> = (0..all.len()).collect();
    fn root(p: &mut [usize], mut i: usize) -> usize {
        while p[i] != i {
            p[i] = p[p[i]];
            i = p[i];
        }
        i
    }
    for i in 0..all.len() {
        for j in i + 1..all.len() {
            let (a, b) = (all[i], all[j]);
            if a.x0 <= b.x1 + SNAP && b.x0 <= a.x1 + SNAP && a.y0 <= b.y1 + SNAP && b.y0 <= a.y1 + SNAP {
                let (x, y) = (root(&mut parent, i), root(&mut parent, j));
                parent[x] = y;
            }
        }
    }
    let mut groups: std::collections::BTreeMap<usize, Vec<usize>> = Default::default();
    for i in 0..all.len() {
        let r = root(&mut parent, i);
        groups.entry(r).or_default().push(i);
    }

    let mut out = Vec::new();
    for g in groups.values() {
        let xs = cluster(g.iter().filter(|&&i| i >= h.len()).map(|&i| all[i].cx()).collect());
        let ys = cluster(g.iter().filter(|&&i| i < h.len()).map(|&i| all[i].cy()).collect());
        if xs.len() < 2 || ys.len() < 2 || (xs.len() - 1) * (ys.len() - 1) < 4 || xs.len() > 60 || ys.len() > 400 {
            continue;
        }
        let rect = Rect::new(xs[0], ys[0], xs[xs.len() - 1], ys[ys.len() - 1]);
        let mut cells = vec![vec![Vec::<&Word>::new(); xs.len() - 1]; ys.len() - 1];
        for w in words.iter().filter(|w| rect.contains(w.rect.cx(), w.rect.cy())) {
            let col = xs.partition_point(|&x| x < w.rect.cx()).clamp(1, xs.len() - 1) - 1;
            let row = ys.partition_point(|&y| y < w.rect.cy()).clamp(1, ys.len() - 1) - 1;
            cells[row][col].push(w);
        }
        let table_rows: Vec<Vec<String>> = cells
            .into_iter()
            .map(|r| {
                r.into_iter()
                    .map(|mut ws| {
                        ws.sort_by(|a, b| {
                            if (a.rect.cy() - b.rect.cy()).abs() > a.rect.height() * 0.5 {
                                a.rect.cy().total_cmp(&b.rect.cy())
                            } else {
                                a.rect.x0.total_cmp(&b.rect.x0)
                            }
                        });
                        ws.iter().map(|w| w.text.as_str()).collect::<Vec<_>>().join(" ")
                    })
                    .collect()
            })
            .collect();
        if table_rows.iter().flatten().any(|c| !c.is_empty()) {
            out.push(Table { page, rect, method: "ruled".into(), rows: table_rows });
        }
    }
    out
}

/// Builds a table from consecutive visual rows by merging their horizontal extents.
fn grid(block: &[Vec<Fragment>]) -> Option<(Rect, Vec<Vec<String>>, Vec<(f32, f32)>)> {
    let multi: Vec<&Fragment> = block.iter().filter(|r| r.len() > 1).flatten().collect();
    let mut spans: Vec<(f32, f32)> = multi.iter().map(|f| (f.rect.x0, f.rect.x1)).collect();
    if spans.is_empty() {
        spans = block.iter().flatten().map(|f| (f.rect.x0, f.rect.x1)).collect();
    }
    spans.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut cols: Vec<(f32, f32)> = Vec::new();
    for (a, b) in spans {
        match cols.last_mut() {
            Some(c) if a <= c.1 + 1.0 => c.1 = c.1.max(b),
            _ => cols.push((a, b)),
        }
    }
    let rect = block.iter().flatten().map(|f| f.rect).reduce(|a, b| a.union(&b))?;
    let cells = block
        .iter()
        .map(|row| {
            let mut out = vec![String::new(); cols.len()];
            for f in row {
                // Nearest column by overlap, then distance.
                let score = |c: &(f32, f32)| f.rect.x1.min(c.1) - f.rect.x0.max(c.0);
                let i = (0..cols.len()).max_by(|&a, &b| score(&cols[a]).total_cmp(&score(&cols[b]))).unwrap_or(0);
                if !out[i].is_empty() {
                    out[i].push(' ');
                }
                out[i].push_str(&f.text());
            }
            out
        })
        .collect();
    Some((rect, cells, cols))
}

fn aligned(frags: Vec<Fragment>, page: u32, exclude: &[Table]) -> Vec<Table> {
    let h = median_height(&frags);
    let frags = frags.into_iter().filter(|f| !exclude.iter().any(|t| t.rect.contains(f.rect.cx(), f.rect.cy()))).collect();
    let all = rows(frags);
    let mut out = Vec::new();
    let mut block: Vec<Vec<Fragment>> = Vec::new();
    let flush = |block: &mut Vec<Vec<Fragment>>, out: &mut Vec<Table>| {
        while block.last().is_some_and(|r| r.len() < 2) {
            block.pop();
        }
        if block.iter().filter(|r| r.len() >= 2).count() >= 3 {
            if let Some((rect, cells, cols)) = grid(block) {
                let lens: usize = block.iter().flatten().map(|f| f.text().chars().count()).sum();
                let count = block.iter().flatten().count();
                // Long "cells" mean these are columns of prose.
                if cols.len() >= 2 && lens / count.max(1) <= 28 {
                    out.push(Table { page, rect, method: "aligned".into(), rows: cells });
                }
            }
        }
        block.clear();
    };
    let mut bottom = 0.0f32;
    for row in all {
        let top = row.iter().map(|f| f.rect.y0).fold(f32::MAX, f32::min);
        if !block.is_empty() && top - bottom > 2.0 * h {
            flush(&mut block, &mut out);
        }
        bottom = row.iter().map(|f| f.rect.y1).fold(f32::MIN, f32::max);
        if row.len() >= 2 {
            block.push(row);
        } else if !block.is_empty() {
            // A lone fragment continues the table only if it sits inside one later column.
            let inside = block.iter().flatten().any(|f| (f.rect.x0 - row[0].rect.x0).abs() < h && block[0][0].rect.x0 + h < row[0].rect.x0);
            if inside {
                block.push(row);
            } else {
                flush(&mut block, &mut out);
            }
        }
    }
    flush(&mut block, &mut out);
    out
}

/// Detects all tables on a page.
pub fn detect(glyphs: &[Glyph], lines: &[Line], words: &[Word], page: u32) -> Vec<Table> {
    let mut tables = ruled(lines, words, page);
    let borderless = aligned(fragments(glyphs), page, &tables);
    tables.extend(borderless);
    tables.sort_by(|a, b| a.rect.y0.total_cmp(&b.rect.y0));
    tables
}

/// The user drew a box around a table: use whatever is inside, even a single row.
pub fn in_region(glyphs: &[Glyph], lines: &[Line], words: &[Word], page: u32, region: Rect) -> Option<Table> {
    let inside: Vec<Line> = lines
        .iter()
        .filter(|l| region.contains((l.x0 + l.x1) / 2.0, (l.y0 + l.y1) / 2.0))
        .copied()
        .collect();
    let words_in: Vec<Word> = words.iter().filter(|w| region.contains(w.rect.cx(), w.rect.cy())).cloned().collect();
    if let Some(t) = ruled(&inside, &words_in, page).into_iter().max_by_key(|t| t.rows.len()) {
        return Some(t);
    }
    let glyphs: Vec<Glyph> = glyphs
        .iter()
        .filter(|g| g.ch.is_whitespace() || region.contains(g.rect.cx(), g.rect.cy()))
        .copied()
        .collect();
    let r = rows(fragments(&glyphs));
    let (_, cells, _) = grid(&r)?;
    Some(Table { page, rect: region, method: "region".into(), rows: cells })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(s: &str, x: f32, y: f32) -> Vec<Glyph> {
        let mut g: Vec<Glyph> = s
            .chars()
            .enumerate()
            .map(|(i, ch)| Glyph { ch, rect: Rect::new(x + i as f32 * 5.0, y, x + i as f32 * 5.0 + 5.0, y + 10.0) })
            .collect();
        g.push(Glyph { ch: '\n', rect: Rect::default() });
        g
    }

    #[test]
    fn borderless_rows_become_cells() {
        let mut g = Vec::new();
        for (i, (a, b)) in [("Name", "Qty"), ("Apple", "3"), ("Pear", "12")].iter().enumerate() {
            g.extend(text(a, 40.0, 40.0 + i as f32 * 14.0));
            g.extend(text(b, 140.0, 40.0 + i as f32 * 14.0));
        }
        let t = detect(&g, &[], &[], 0);
        assert_eq!(t.len(), 1);
        assert_eq!(t[0].rows, vec![vec!["Name", "Qty"], vec!["Apple", "3"], vec!["Pear", "12"]]);
    }
}
