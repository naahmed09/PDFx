//! Document objects read with lopdf. Every object is untrusted: walks are depth and
//! cycle limited, and a bad entry becomes a `Failure` instead of stopping the scan.
use crate::model::*;
use crate::sanitize;
use lopdf::{decode_text_string, Dictionary, Document, Object, ObjectId};
use pdfium_render::prelude::PdfDocument;
use std::collections::{HashMap, HashSet};
use std::path::Path;

const MAX_DEPTH: u32 = 40;
const MAX_ITEMS: usize = 100_000;

fn resolve<'a>(doc: &'a Document, o: &'a Object) -> &'a Object {
    doc.dereference(o).map(|(_, o)| o).unwrap_or(o)
}
fn get<'a>(doc: &'a Document, d: &'a Dictionary, k: &[u8]) -> Option<&'a Object> {
    d.get(k).ok().map(|o| resolve(doc, o))
}
fn dict<'a>(doc: &'a Document, d: &'a Dictionary, k: &[u8]) -> Option<&'a Dictionary> {
    match get(doc, d, k)? {
        Object::Dictionary(d) => Some(d),
        Object::Stream(s) => Some(&s.dict),
        _ => None,
    }
}
fn array<'a>(doc: &'a Document, d: &'a Dictionary, k: &[u8]) -> &'a [Object] {
    get(doc, d, k).and_then(|o| o.as_array().ok()).map(Vec::as_slice).unwrap_or(&[])
}
fn name(doc: &Document, d: &Dictionary, k: &[u8]) -> String {
    get(doc, d, k).and_then(|o| o.as_name().ok()).map(|n| String::from_utf8_lossy(n).into_owned()).unwrap_or_default()
}
fn string_of(o: &Object) -> String {
    match o {
        Object::String(b, _) => decode_text_string(o).unwrap_or_else(|_| String::from_utf8_lossy(b).into_owned()),
        Object::Name(n) => String::from_utf8_lossy(n).into_owned(),
        Object::Integer(i) => i.to_string(),
        Object::Real(r) => r.to_string(),
        Object::Boolean(b) => b.to_string(),
        _ => String::new(),
    }
}
fn text(doc: &Document, d: &Dictionary, k: &[u8]) -> String {
    get(doc, d, k).map(string_of).unwrap_or_default()
}

/// `D:YYYYMMDDHHmmSS+01'00'` to `YYYY-MM-DD HH:MM:SS +01:00`.
pub fn pdf_date(raw: &str) -> String {
    let s = raw.strip_prefix("D:").unwrap_or(raw);
    let digits: String = s.chars().take_while(char::is_ascii_digit).collect();
    if digits.len() < 8 {
        return raw.to_string();
    }
    let part = |a: usize, b: usize| digits.get(a..b).unwrap_or("00");
    let zone = s[digits.len()..].replace('\'', ":");
    let zone = zone.trim_end_matches(':');
    format!("{}-{}-{} {}:{}:{} {}", part(0, 4), part(4, 6), part(6, 8), part(8, 10), part(10, 12), part(12, 14), zone).trim_end().to_string()
}

struct Ctx<'a> {
    doc: &'a Document,
    pages: HashMap<ObjectId, u32>,
    named: HashMap<Vec<u8>, Object>,
    out: DocObjects,
    /// Attachment contents, in the same order as `out.attachments`.
    pending: Vec<Vec<u8>>,
}

/// Flattens a name tree into (key, value) pairs.
fn name_tree<'a>(doc: &'a Document, node: &'a Dictionary) -> Vec<(Vec<u8>, &'a Object)> {
    let mut out = Vec::new();
    let mut stack = vec![(node, 0)];
    let mut seen: HashSet<*const Dictionary> = HashSet::new();
    while let Some((node, depth)) = stack.pop() {
        if depth > MAX_DEPTH || !seen.insert(node) || out.len() > MAX_ITEMS {
            continue;
        }
        for pair in array(doc, node, b"Names").chunks(2) {
            if let [Object::String(k, _), v] = pair {
                out.push((k.clone(), v));
            }
        }
        for kid in array(doc, node, b"Kids").iter().rev() {
            if let Ok(d) = resolve(doc, kid).as_dict() {
                stack.push((d, depth + 1));
            }
        }
    }
    out
}

impl<'a> Ctx<'a> {
    fn fail(&mut self, page: Option<u32>, what: &str, error: impl ToString) {
        self.out.failures.push(Failure::new(page, what, error));
    }

    /// Resolves a destination or action to (page, url).
    fn target(&self, d: &Dictionary) -> (Option<u32>, Option<String>) {
        let doc = self.doc;
        if let Some(a) = dict(doc, d, b"A") {
            return match name(doc, a, b"S").as_str() {
                "URI" => (None, Some(text(doc, a, b"URI"))),
                "GoTo" => (a.get(b"D").ok().and_then(|o| self.destination(o, 0)), None),
                "GoToR" | "Launch" => (None, Some(format!("file: {}", file_spec_name(doc, a.get(b"F").ok())))),
                "JavaScript" => (None, Some("(JavaScript action, not executed)".into())),
                other => (None, Some(format!("({other} action, not executed)"))),
            };
        }
        (d.get(b"Dest").ok().and_then(|o| self.destination(o, 0)), None)
    }

    fn destination(&self, o: &Object, depth: u32) -> Option<u32> {
        if depth > 4 {
            return None;
        }
        match resolve(self.doc, o) {
            Object::Array(a) => match a.first()? {
                Object::Reference(r) => self.pages.get(r).copied(),
                Object::Integer(i) => u32::try_from(*i).ok(),
                _ => None,
            },
            Object::Name(n) | Object::String(n, _) => self.named.get(n).and_then(|o| self.destination(o, depth + 1)),
            Object::Dictionary(d) => d.get(b"D").ok().and_then(|o| self.destination(o, depth + 1)),
            _ => None,
        }
    }

    fn metadata(&mut self) {
        let doc = self.doc;
        let mut meta = vec![("PDF version".to_string(), doc.version.clone()), ("Pages".to_string(), self.pages.len().to_string())];
        if let Some(info) = dict(doc, &doc.trailer, b"Info") {
            for (k, v) in info.iter() {
                let key = String::from_utf8_lossy(k).into_owned();
                let mut value = string_of(resolve(doc, v));
                if key.ends_with("Date") {
                    value = pdf_date(&value);
                }
                if !value.is_empty() {
                    meta.push((key, value));
                }
            }
        }
        self.out.metadata = meta;
        if let Ok(catalog) = doc.catalog() {
            if let Some(Object::Stream(s)) = get(doc, catalog, b"Metadata") {
                let bytes = s.decompressed_content_with_limit(8 << 20).unwrap_or_else(|_| s.content.clone());
                self.out.xmp = String::from_utf8_lossy(&bytes).into_owned();
            }
            let has_js = dict(doc, catalog, b"Names").is_some_and(|n| n.has(b"JavaScript"))
                || dict(doc, catalog, b"OpenAction").is_some_and(|a| name(doc, a, b"S") == "JavaScript");
            if has_js {
                self.out.metadata.push(("JavaScript".into(), "present in file; never executed by this app".into()));
            }
        }
    }

    fn bookmarks(&mut self) {
        let doc = self.doc;
        let Ok(catalog) = doc.catalog() else { return };
        let Some(outlines) = dict(doc, catalog, b"Outlines") else { return };
        let mut stack: Vec<(ObjectId, u32)> = Vec::new();
        if let Ok(Object::Reference(r)) = outlines.get(b"First") {
            stack.push((*r, 0));
        }
        let mut seen = HashSet::new();
        while let Some((id, level)) = stack.pop() {
            if !seen.insert(id) || level > MAX_DEPTH || self.out.bookmarks.len() > MAX_ITEMS {
                continue;
            }
            let item = match doc.get_dictionary(id) {
                Ok(d) => d,
                Err(e) => {
                    self.fail(None, "bookmark", e);
                    continue;
                }
            };
            let (page, url) = self.target(item);
            self.out.bookmarks.push(Bookmark { level, title: text(doc, item, b"Title"), page, url });
            // Sibling first so that children are popped before it.
            if let Ok(Object::Reference(r)) = item.get(b"Next") {
                stack.push((*r, level));
            }
            if let Ok(Object::Reference(r)) = item.get(b"First") {
                stack.push((*r, level + 1));
            }
        }
    }

    fn annotations(&mut self, pdfium: &PdfDocument) {
        let doc = self.doc;
        let mut ids: Vec<(u32, ObjectId)> = self.pages.iter().map(|(id, n)| (*n, *id)).collect();
        ids.sort();
        for (page, id) in ids {
            let Ok(pd) = doc.get_dictionary(id) else {
                self.fail(Some(page), "annotations", "page dictionary is unreadable");
                continue;
            };
            let list = array(doc, pd, b"Annots");
            if list.is_empty() {
                continue;
            }
            let height = pdfium.pages().page_size(page as i32).map(|r| r.height().value).unwrap_or(792.0);
            for entry in list {
                let Ok(a) = resolve(doc, entry).as_dict() else {
                    self.fail(Some(page), "annotation", "object is missing or not a dictionary");
                    continue;
                };
                let kind = name(doc, a, b"Subtype");
                let r: Vec<f32> = array(doc, a, b"Rect").iter().filter_map(|o| resolve(doc, o).as_float().ok()).collect();
                let rect = if r.len() == 4 { Rect::new(r[0], height - r[1], r[2], height - r[3]) } else { Rect::default() };
                match kind.as_str() {
                    "Link" => {
                        let (target_page, url) = self.target(a);
                        self.out.links.push(Link { page, rect, url, target_page });
                    }
                    "Widget" | "Popup" => {}
                    "FileAttachment" => {
                        if let Some(fs) = dict(doc, a, b"FS") {
                            self.attachment(fs, text(doc, a, b"Contents"), Some(page));
                        }
                    }
                    _ => self.out.annotations.push(Annotation {
                        page,
                        kind,
                        author: text(doc, a, b"T"),
                        contents: text(doc, a, b"Contents"),
                        modified: pdf_date(&text(doc, a, b"M")),
                        is_reply: a.has(b"IRT"),
                    }),
                }
            }
        }
    }

    fn forms(&mut self) {
        let doc = self.doc;
        let Ok(catalog) = doc.catalog() else { return };
        let Some(form) = dict(doc, catalog, b"AcroForm") else { return };
        let mut stack: Vec<(&Object, String, String, String, u32)> =
            array(doc, form, b"Fields").iter().rev().map(|o| (o, String::new(), String::new(), String::new(), 0)).collect();
        let mut seen: HashSet<ObjectId> = HashSet::new();
        while let Some((obj, prefix, inherited_type, inherited_value, depth)) = stack.pop() {
            if let Object::Reference(r) = obj {
                if !seen.insert(*r) {
                    continue;
                }
            }
            let Ok(f) = resolve(doc, obj).as_dict() else {
                self.fail(None, "form field", "object is missing or not a dictionary");
                continue;
            };
            let part = text(doc, f, b"T");
            let full = match (prefix.is_empty(), part.is_empty()) {
                (_, true) => prefix.clone(),
                (true, false) => part.clone(),
                (false, false) => format!("{prefix}.{part}"),
            };
            let ft = Some(name(doc, f, b"FT")).filter(|s| !s.is_empty()).unwrap_or(inherited_type);
            let value = match get(doc, f, b"V") {
                Some(Object::Array(a)) => a.iter().map(|o| string_of(resolve(doc, o))).collect::<Vec<_>>().join(", "),
                Some(v) => string_of(v),
                None => inherited_value,
            };
            // Kids without a name are widgets of this field, not fields.
            let kids: Vec<&Object> = array(doc, f, b"Kids")
                .iter()
                .filter(|k| resolve(doc, k).as_dict().is_ok_and(|d| d.has(b"T")))
                .collect();
            if !kids.is_empty() && depth < MAX_DEPTH {
                stack.extend(kids.into_iter().rev().map(|k| (k, full.clone(), ft.clone(), value.clone(), depth + 1)));
                continue;
            }
            if ft == "Sig" {
                if let Some(v) = dict(doc, f, b"V") {
                    self.signature(full.clone(), v);
                }
            }
            let flags = get(doc, f, b"Ff").and_then(|o| o.as_i64().ok()).unwrap_or(0);
            let kind = match ft.as_str() {
                "Tx" => "text",
                "Btn" if flags & (1 << 15) != 0 => "radio button",
                "Btn" if flags & (1 << 16) != 0 => "push button",
                "Btn" => "checkbox",
                "Ch" if flags & (1 << 17) != 0 => "drop-down",
                "Ch" => "list",
                "Sig" => "signature",
                _ => "unknown",
            };
            let options = array(doc, f, b"Opt")
                .iter()
                .map(|o| match resolve(doc, o) {
                    Object::Array(p) => p.last().map(|x| string_of(resolve(doc, x))).unwrap_or_default(),
                    other => string_of(other),
                })
                .collect();
            let value = if ft == "Sig" { if f.has(b"V") { "signed".into() } else { "not signed".into() } } else { value };
            self.out.forms.push(FormField { name: full, kind: kind.into(), value, options });
        }
    }

    fn signature(&mut self, field: String, v: &Dictionary) {
        let doc = self.doc;
        let range: Vec<i64> = array(doc, v, b"ByteRange").iter().filter_map(|o| o.as_i64().ok()).collect();
        self.out.signatures.push(Signature {
            field,
            signer: text(doc, v, b"Name"),
            date: pdf_date(&text(doc, v, b"M")),
            reason: text(doc, v, b"Reason"),
            location: text(doc, v, b"Location"),
            contact: text(doc, v, b"ContactInfo"),
            format: format!("{} {}", name(doc, v, b"Filter"), name(doc, v, b"SubFilter")),
            // The caller fills this in once the file length is known.
            covers_whole_file: false,
            status: format!("NOT VERIFIED|{}", if range.len() == 4 { range[2] + range[3] } else { -1 }),
        });
    }

    fn attachment(&mut self, fs: &Dictionary, description: String, page: Option<u32>) {
        let doc = self.doc;
        let original = file_spec_name_dict(doc, fs);
        let Some(stream) = dict(doc, fs, b"EF")
            .and_then(|ef| get(doc, ef, b"UF").or_else(|| get(doc, ef, b"F")))
            .and_then(|o| o.as_stream().ok())
        else {
            self.fail(page, &format!("attachment \"{original}\""), "no embedded data (it may refer to an external file)");
            return;
        };
        let data = if stream.dict.has(b"Filter") {
            stream.decompressed_content_with_limit(512 << 20).map_err(|e| e.to_string())
        } else {
            Ok(stream.content.clone())
        };
        let data = match data {
            Ok(d) => d,
            Err(e) => return self.fail(page, &format!("attachment \"{original}\""), e),
        };
        let mut used: HashSet<String> = self.out.attachments.iter().map(|a| a.name.to_lowercase()).collect();
        let safe = sanitize::unique(&sanitize::file_name(&original), &mut used);
        let description = if description.is_empty() { text(doc, fs, b"Desc") } else { description };
        self.out.attachments.push(Attachment {
            name: safe,
            original_name: original,
            description,
            size: data.len() as u64,
            // Stored under a neutral name; the real name is applied only on export.
            file: String::new(),
        });
        self.pending.push(data);
    }

    fn fonts(&mut self) {
        let doc = self.doc;
        let mut found: HashMap<(String, String), Font> = HashMap::new();
        for obj in doc.objects.values() {
            let Ok(d) = obj.as_dict() else { continue };
            if name(doc, d, b"Type") != "Font" {
                continue;
            }
            let kind = name(doc, d, b"Subtype");
            if kind.starts_with("CIDFontType") {
                continue; // reported through its Type0 parent
            }
            let base = Some(name(doc, d, b"BaseFont")).filter(|s| !s.is_empty()).unwrap_or_else(|| name(doc, d, b"Name"));
            let subset = base.len() > 7 && base.as_bytes()[6] == b'+' && base[..6].bytes().all(|b| b.is_ascii_uppercase());
            let display = if subset { base[7..].to_string() } else { base.clone() };
            let descriptor = dict(doc, d, b"FontDescriptor").or_else(|| {
                let child = array(doc, d, b"DescendantFonts").first()?;
                dict(doc, resolve(doc, child).as_dict().ok()?, b"FontDescriptor")
            });
            let embedded = kind == "Type3" || descriptor.is_some_and(|f| f.has(b"FontFile") || f.has(b"FontFile2") || f.has(b"FontFile3"));
            let encoding = match get(doc, d, b"Encoding") {
                Some(Object::Name(n)) => String::from_utf8_lossy(n).into_owned(),
                Some(Object::Dictionary(e)) => name(doc, e, b"BaseEncoding"),
                _ => String::new(),
            };
            found.insert((display.clone(), kind.clone()), Font { name: display, kind, embedded, subset, encoding });
        }
        let mut fonts: Vec<Font> = found.into_values().collect();
        fonts.sort_by(|a, b| a.name.cmp(&b.name).then(a.kind.cmp(&b.kind)));
        self.out.fonts = fonts;
    }
}

fn file_spec_name_dict(doc: &Document, fs: &Dictionary) -> String {
    let n = text(doc, fs, b"UF");
    if n.is_empty() {
        text(doc, fs, b"F")
    } else {
        n
    }
}

fn file_spec_name(doc: &Document, o: Option<&Object>) -> String {
    match o.map(|o| resolve(doc, o)) {
        Some(Object::Dictionary(d)) => file_spec_name_dict(doc, d),
        Some(other) => string_of(other),
        None => String::new(),
    }
}

/// Runs one section, turning a panic into a recorded failure.
fn section(ctx: &mut Ctx, what: &str, f: impl FnOnce(&mut Ctx)) {
    if std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| f(ctx))).is_err() {
        ctx.fail(None, what, "this part of the file crashed the parser");
    }
}

pub fn collect(doc: &Document, pdfium: &PdfDocument, file_len: u64, out: &Path) -> DocObjects {
    let pages = doc.get_pages().into_iter().map(|(n, id)| (id, n - 1)).collect();
    let mut named = HashMap::new();
    if let Ok(catalog) = doc.catalog() {
        if let Some(tree) = dict(doc, catalog, b"Names").and_then(|n| dict(doc, n, b"Dests")) {
            named.extend(name_tree(doc, tree).into_iter().map(|(k, v)| (k, v.clone())));
        }
        if let Some(dests) = dict(doc, catalog, b"Dests") {
            named.extend(dests.iter().map(|(k, v)| (k.clone(), v.clone())));
        }
    }
    let mut ctx = Ctx { doc, pages, named, out: DocObjects::default(), pending: Vec::new() };
    section(&mut ctx, "metadata", |c| c.metadata());
    section(&mut ctx, "bookmarks", |c| c.bookmarks());
    section(&mut ctx, "embedded files", |c| {
        let doc = c.doc;
        let Ok(catalog) = doc.catalog() else { return };
        let Some(tree) = dict(doc, catalog, b"Names").and_then(|n| dict(doc, n, b"EmbeddedFiles")) else { return };
        for (key, value) in name_tree(doc, tree) {
            match resolve(doc, value).as_dict() {
                Ok(fs) => c.attachment(fs, String::new(), None),
                Err(e) => c.fail(None, &format!("attachment \"{}\"", String::from_utf8_lossy(&key)), e),
            }
        }
    });
    section(&mut ctx, "annotations and links", |c| c.annotations(pdfium));
    section(&mut ctx, "form fields", |c| c.forms());
    section(&mut ctx, "fonts", |c| c.fonts());

    for s in &mut ctx.out.signatures {
        let end: i64 = s.status.split('|').nth(1).and_then(|v| v.parse().ok()).unwrap_or(-1);
        s.covers_whole_file = end >= 0 && end as u64 == file_len;
        s.status = "Not cryptographically verified".into();
    }
    for (i, (a, data)) in ctx.out.attachments.iter_mut().zip(&ctx.pending).enumerate() {
        let path = out.join(format!("attachment-{i}.bin"));
        match std::fs::write(&path, data) {
            Ok(()) => a.file = path.to_string_lossy().into_owned(),
            Err(e) => ctx.out.failures.push(Failure::new(None, format!("attachment \"{}\"", a.name), e)),
        }
    }
    ctx.out.attachments.retain(|a| !a.file.is_empty());
    ctx.out
}

#[cfg(test)]
mod tests {
    #[test]
    fn dates() {
        assert_eq!(super::pdf_date("D:20240131235959+01'00'"), "2024-01-31 23:59:59 +01:00");
        assert_eq!(super::pdf_date("yesterday"), "yesterday");
    }
}
