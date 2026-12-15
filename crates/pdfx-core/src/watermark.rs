//! Keeps watermarks such as "UNOFFICIAL TRANSCRIPT" out of extracted text and tables.
//! The page itself is never changed, and watermark text found in a PDF is reported
//! separately rather than thrown away.
use crate::model::{Rect, Word};

/// What PDFium reports about one character.
#[derive(Clone, Copy, Debug)]
pub struct Style {
    pub angle: f32,
    pub size: f32,
    /// Red, green, blue, alpha.
    pub color: (u8, u8, u8, u8),
}

/// Watermarks are light or see-through, and either diagonal or much larger than the text.
/// White text is left alone: it is usually a heading on a dark band.
pub fn is_watermark(s: Style, body_size: f32) -> bool {
    let (r, g, b, a) = s.color;
    let light = 0.3 * r as f32 + 0.59 * g as f32 + 0.11 * b as f32;
    let grey = r.max(g).max(b) - r.min(g).min(b) < 40;
    let see_through = a < 160;
    let faint = see_through || (light > 140.0 && light < 235.0);
    let off_axis = s.angle.rem_euclid(90.0);
    let diagonal = off_axis > 10.0 && off_axis < 80.0;
    let large = s.size >= 1.8 * body_size;
    if diagonal {
        faint || (large && light > 100.0 && light < 235.0)
    } else {
        faint && (grey || see_through) && s.size >= 28.0 && s.size >= 2.5 * body_size
    }
}

/// The distinct words of the removed text, so a tiled mark is named once.
pub fn label(removed: &str) -> String {
    let mut seen: Vec<&str> = Vec::new();
    for word in removed.split_whitespace() {
        if !seen.contains(&word) && seen.len() < 12 {
            seen.push(word);
        }
    }
    seen.join(" ")
}

/// Turns light gray to white on a scan, which removes most printed watermarks and
/// tinted security paper. Pages with no dark ink are left as they are.
pub fn whiten(image: &mut image::GrayImage) {
    let dark = image.pixels().filter(|p| p.0[0] < 90).count();
    if dark * 500 < (image.width() * image.height()) as usize {
        return;
    }
    for p in image.pixels_mut() {
        if p.0[0] > 170 {
            p.0[0] = 255;
        }
    }
}

/// Adds the words of a second OCR pass that do not overlap anything already found.
/// Returns how many were added.
pub fn add_missing(words: &mut Vec<Word>, second: Vec<Word>) -> usize {
    let overlaps = |a: &Rect, b: &Rect| a.x0 < b.x1 && b.x0 < a.x1 && a.y0 < b.y1 && b.y0 < a.y1;
    let found = words.len();
    for word in second {
        // Stray marks from rules and noise are not worth adding.
        if word.text.chars().any(char::is_alphanumeric) && !words[..found].iter().any(|w| overlaps(&w.rect, &word.rect)) {
            words.push(word);
        }
    }
    words.len() - found
}

#[cfg(test)]
mod tests {
    use super::*;

    fn style(angle: f32, size: f32, grey: u8, alpha: u8) -> Style {
        Style { angle, size, color: (grey, grey, grey, alpha) }
    }

    #[test]
    fn faint_diagonal_or_oversized_text_is_a_watermark_and_normal_text_is_not() {
        assert!(is_watermark(style(52.0, 52.0, 128, 76), 11.0));
        assert!(is_watermark(style(35.0, 18.0, 153, 89), 11.0));
        assert!(is_watermark(style(0.0, 44.0, 191, 255), 11.0));
        assert!(!is_watermark(style(0.0, 11.0, 0, 255), 11.0), "body text");
        assert!(!is_watermark(style(45.0, 10.0, 0, 255), 11.0), "black chart label");
        assert!(!is_watermark(style(90.0, 11.0, 128, 255), 11.0), "sideways grey label");
        assert!(!is_watermark(style(0.0, 30.0, 255, 255), 11.0), "white heading");
        assert!(!is_watermark(style(0.0, 30.0, 0, 255), 11.0), "black heading");
    }

    #[test]
    fn a_tiled_mark_is_named_once() {
        assert_eq!(label("UNOFFICIAL TRANSCRIPT UNOFFICIAL\nTRANSCRIPT"), "UNOFFICIAL TRANSCRIPT");
    }
}
