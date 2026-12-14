//! File names taken from a PDF are untrusted.
use std::collections::HashSet;

/// Returns a plain file name that is valid on macOS and Windows.
pub fn file_name(raw: &str) -> String {
    let base = raw.rsplit(['/', '\\']).next().unwrap_or("");
    let cleaned: String = base
        .chars()
        .filter(|c| !matches!(c, '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}' | '\u{feff}'))
        .map(|c| if c.is_control() || "<>:\"|?*".contains(c) { '_' } else { c })
        .collect();
    // Leading dots hide files; Windows strips trailing dots and spaces.
    let mut name = cleaned.trim().trim_start_matches('.').trim_end_matches(['.', ' ']).to_string();
    if name.is_empty() {
        name = "attachment".into();
    }
    let stem = name.split('.').next().unwrap_or("").trim().to_ascii_uppercase();
    let reserved = matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || (stem.len() == 4 && (stem.starts_with("COM") || stem.starts_with("LPT")) && stem.ends_with(|c: char| c.is_ascii_digit()));
    if reserved {
        name = format!("_{name}");
    }
    truncate(&name, 180)
}

fn truncate(name: &str, max: usize) -> String {
    if name.len() <= max {
        return name.to_string();
    }
    let ext = match name.rfind('.') {
        Some(i) if name.len() - i <= 16 => &name[i..],
        _ => "",
    };
    let mut end = max - ext.len();
    while !name.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}{}", &name[..end], ext)
}

/// Makes `name` unique (case-insensitively) within `used`.
pub fn unique(name: &str, used: &mut HashSet<String>) -> String {
    let (stem, ext) = match name.rfind('.') {
        Some(i) if i > 0 => (&name[..i], &name[i..]),
        _ => (name, ""),
    };
    let mut candidate = name.to_string();
    let mut n = 1;
    while !used.insert(candidate.to_lowercase()) {
        n += 1;
        candidate = format!("{stem} ({n}){ext}");
    }
    candidate
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blocks_traversal_and_reserved_names() {
        assert_eq!(file_name("../../etc/passwd"), "passwd");
        assert_eq!(file_name("..\\..\\evil.exe"), "evil.exe");
        assert_eq!(file_name(".."), "attachment");
        assert_eq!(file_name("con.txt"), "_con.txt");
        assert_eq!(file_name("a<b>:c?.txt"), "a_b__c_.txt");
        assert_eq!(file_name("invoice\u{202e}fdp.exe"), "invoicefdp.exe");
        assert!(file_name(&"é".repeat(300)).len() <= 180);
    }

    #[test]
    fn unique_names_ignore_case() {
        let mut used = HashSet::new();
        assert_eq!(unique("a.txt", &mut used), "a.txt");
        assert_eq!(unique("A.txt", &mut used), "A (2).txt");
    }
}
