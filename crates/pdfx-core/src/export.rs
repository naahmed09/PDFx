//! Turns extracted results into files and clipboard payloads.
use crate::engine::Store;
use crate::model::*;
use crate::sanitize;
use rust_xlsxwriter::{Format, Workbook};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::HashSet;
use std::io::Write;
use std::path::{Path, PathBuf};

/// One selectable item. An empty selection means everything.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct ItemRef {
    pub kind: String,
    #[serde(default)]
    pub page: Option<u32>,
    #[serde(default)]
    pub index: Option<u32>,
}

impl ItemRef {
    pub fn new(kind: &str, page: Option<u32>, index: Option<u32>) -> Self {
        ItemRef { kind: kind.into(), page, index }
    }
}

pub const SECTIONS: [&str; 7] = ["metadata", "bookmarks", "links", "annotations", "forms", "fonts", "signatures"];

pub struct Selected<'a> {
    pub pages: Vec<&'a PageData>,
    pub images: Vec<(String, &'a ImageItem)>,
    pub tables: Vec<(String, &'a Table)>,
    pub attachments: Vec<&'a Attachment>,
    /// Each section holds only the selected entries.
    pub sections: Vec<(&'static str, Vec<Value>)>,
}

fn section_values(o: &DocObjects, name: &str) -> Vec<Value> {
    fn all<T: Serialize>(v: &[T]) -> Vec<Value> {
        v.iter().filter_map(|x| serde_json::to_value(x).ok()).collect()
    }
    match name {
        "metadata" => {
            let mut v: Vec<Value> = o.metadata.iter().map(|(k, v)| json!({ "name": k, "value": v })).collect();
            if !o.xmp.is_empty() {
                v.push(json!({ "name": "XMP", "value": o.xmp }));
            }
            v
        }
        "bookmarks" => all(&o.bookmarks),
        "links" => all(&o.links),
        "annotations" => all(&o.annotations),
        "forms" => all(&o.forms),
        "fonts" => all(&o.fonts),
        "signatures" => all(&o.signatures),
        _ => Vec::new(),
    }
}

pub fn select<'a>(store: &'a Store, items: &[ItemRef]) -> Selected<'a> {
    let everything = items.is_empty();
    let wants = |kind: &str, page: Option<u32>, index: u32| {
        everything
            || items.iter().any(|i| {
                i.kind == kind
                    && match i.index {
                        // A specific item: the page must match exactly (None for unplaced images).
                        Some(n) => n == index && i.page == page,
                        None => i.page.is_none() || i.page == page,
                    }
            })
    };
    let pages = store.pages.values().filter(|p| wants("text", Some(p.index), 0)).collect();

    let mut images = Vec::new();
    let mut seen = HashSet::new();
    let placed = store.pages.values().flat_map(|p| p.images.iter().enumerate());
    for (i, img) in placed.chain(store.orphans.iter().enumerate()) {
        if wants("image", img.page, i as u32) && seen.insert(img.id.clone()) {
            let place = img.page.map_or("unplaced".into(), |p| format!("p{:04}", p + 1));
            images.push((format!("{place}-image-{}.{}", &img.id, img.ext), img));
        }
    }
    let mut tables = Vec::new();
    for p in store.pages.values() {
        for (i, t) in p.tables.iter().enumerate() {
            if wants("table", Some(p.index), i as u32) {
                tables.push((format!("p{:04}-table-{}", p.index + 1, i + 1), t));
            }
        }
    }
    let mut attachments = Vec::new();
    let mut sections = Vec::new();
    if let Some(o) = &store.objects {
        attachments = o.attachments.iter().enumerate().filter(|(i, _)| wants("attachment", None, *i as u32)).map(|(_, a)| a).collect();
        for name in SECTIONS {
            let v: Vec<Value> = section_values(o, name).into_iter().enumerate().filter(|(i, _)| wants(name, None, *i as u32)).map(|(_, v)| v).collect();
            if !v.is_empty() {
                sections.push((name, v));
            }
        }
    }
    Selected { pages, images, tables, attachments, sections }
}

pub fn page_heading(p: &PageData) -> String {
    let tag = if p.source == TextSource::Ocr { " [OCR output]" } else { "" };
    format!("Page {}{tag}", p.index + 1)
}

pub fn text_of(pages: &[&PageData]) -> String {
    if pages.len() == 1 {
        let p = pages[0];
        return if p.source == TextSource::Ocr { format!("[OCR output]\n{}", p.text) } else { p.text.clone() };
    }
    pages.iter().map(|p| format!("--- {} ---\n{}\n", page_heading(p), p.text)).collect::<Vec<_>>().join("\n")
}

/// Spreadsheets run cells that start like formulas, and PDF text is untrusted.
pub fn guard(cell: &str) -> String {
    let risky = match cell.chars().next() {
        Some('=' | '@' | '\t' | '\r') => true,
        Some('+' | '-') => cell.trim_start_matches(['+', '-']).chars().any(|c| !(c.is_ascii_digit() || ".,% $€£()".contains(c))),
        _ => false,
    };
    if risky {
        format!("'{cell}")
    } else {
        cell.to_string()
    }
}

pub fn csv(rows: &[Vec<String>]) -> String {
    let field = |c: &String| {
        let c = guard(c);
        if c.contains([',', '"', '\n', '\r']) {
            format!("\"{}\"", c.replace('"', "\"\""))
        } else {
            c
        }
    };
    rows.iter().map(|r| r.iter().map(field).collect::<Vec<_>>().join(",") + "\r\n").collect()
}

pub fn tsv(rows: &[Vec<String>]) -> String {
    rows.iter()
        .map(|r| r.iter().map(|c| guard(c).replace(['\t', '\n', '\r'], " ")).collect::<Vec<_>>().join("\t"))
        .collect::<Vec<_>>()
        .join("\n")
}

pub fn escape_html(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

/// (HTML, tab-separated text) for one or more tables.
pub fn table_clipboard(tables: &[&Table]) -> (String, String) {
    let html = tables
        .iter()
        .map(|t| {
            let body: String = t
                .rows
                .iter()
                .map(|r| format!("<tr>{}</tr>", r.iter().map(|c| format!("<td>{}</td>", escape_html(&guard(c)))).collect::<String>()))
                .collect();
            format!("<table border=\"1\">{body}</table>")
        })
        .collect::<Vec<_>>()
        .join("<br>");
    let text = tables.iter().map(|t| tsv(&t.rows)).collect::<Vec<_>>().join("\n\n");
    (format!("<meta charset=\"utf-8\">{html}"), text)
}

fn md_cell(s: &str) -> String {
    escape_html(s).replace('|', "\\|").replace('\n', " ")
}

/// Flattens a JSON object into (column names, row).
fn record(v: &Value) -> (Vec<String>, Vec<String>) {
    let Some(map) = v.as_object() else { return (vec!["value".into()], vec![v.to_string()]) };
    let show = |v: &Value| match v {
        Value::String(s) => s.clone(),
        Value::Null => String::new(),
        Value::Array(a) => a.iter().map(|x| x.as_str().map_or_else(|| x.to_string(), String::from)).collect::<Vec<_>>().join("; "),
        other => other.to_string(),
    };
    // Page numbers are stored from zero and shown from one.
    let cell = |k: &str, v: &Value| match (k, v.as_u64()) {
        ("page" | "target_page", Some(n)) => (n + 1).to_string(),
        _ => show(v),
    };
    map.iter().filter(|(k, _)| *k != "rect").map(|(k, v)| (k.clone(), cell(k, v))).unzip()
}

pub fn section_rows(values: &[Value]) -> Vec<Vec<String>> {
    let mut rows = Vec::new();
    for (i, v) in values.iter().enumerate() {
        let (head, row) = record(v);
        if i == 0 {
            rows.push(head);
        }
        rows.push(row);
    }
    rows
}

pub fn markdown(s: &Selected, linked: bool) -> String {
    let mut out = String::new();
    for p in &s.pages {
        // Fenced so that page text is never interpreted as Markdown or HTML.
        let mut fence = "```".to_string();
        while p.text.contains(&fence) {
            fence.push('`');
        }
        out += &format!("## {}\n\n{fence}text\n{}\n{fence}\n\n", page_heading(p), p.text);
    }
    if !s.tables.is_empty() {
        out += "## Tables\n\n";
        for (name, t) in &s.tables {
            out += &format!("### {name}\n\n");
            for (i, row) in t.rows.iter().enumerate() {
                out += &format!("| {} |\n", row.iter().map(|c| md_cell(c)).collect::<Vec<_>>().join(" | "));
                if i == 0 {
                    out += &format!("|{}\n", " --- |".repeat(row.len()));
                }
            }
            out += "\n";
        }
    }
    if !s.images.is_empty() {
        out += "## Images\n\n";
        for (name, i) in &s.images {
            if linked {
                out += &format!("![{name}](images/{name}) {}×{}\n\n", i.width, i.height);
            } else {
                out += &format!("- {name} ({}×{})\n", i.width, i.height);
            }
        }
        out += "\n";
    }
    if !s.attachments.is_empty() {
        out += "## Attachments\n\n";
        for a in &s.attachments {
            out += &format!("- {} ({} bytes)\n", md_cell(&a.name), a.size);
        }
        out += "\n";
    }
    for (name, values) in &s.sections {
        out += &format!("## {name}\n\n");
        for v in values {
            let (head, row) = record(v);
            let parts: Vec<String> = head.iter().zip(&row).filter(|(_, r)| !r.is_empty()).map(|(h, r)| format!("{h}: {}", md_cell(r))).collect();
            out += &format!("- {}\n", parts.join("; "));
        }
        out += "\n";
    }
    out
}

pub fn json_of(store: &Store, s: &Selected) -> String {
    let pages: Vec<Value> = s
        .pages
        .iter()
        .map(|p| json!({ "page": p.index + 1, "width": p.width, "height": p.height, "source": p.source, "text": p.text }))
        .collect();
    let tables: Vec<Value> = s.tables.iter().map(|(n, t)| json!({ "name": n, "page": t.page + 1, "method": t.method, "rows": t.rows })).collect();
    let images: Vec<Value> = s
        .images
        .iter()
        .map(|(n, i)| json!({ "name": n, "page": i.page.map(|p| p + 1), "width": i.width, "height": i.height, "transparency": i.alpha, "note": i.note }))
        .collect();
    let attachments: Vec<Value> = s.attachments.iter().map(|a| json!({ "name": a.name, "original_name": a.original_name, "size": a.size, "description": a.description })).collect();
    let mut root = json!({
        "source": store.info.file_name,
        "page_count": store.info.page_count,
        "pages": pages, "tables": tables, "images": images, "attachments": attachments,
        "failures": store.failures(),
    });
    for (name, v) in &s.sections {
        root[*name] = Value::Array(v.clone());
    }
    serde_json::to_string_pretty(&root).unwrap_or_default()
}

pub fn xlsx(s: &Selected) -> Result<Vec<u8>, String> {
    let mut book = Workbook::new();
    let bold = Format::new().set_bold();
    let mut used = HashSet::new();
    let mut sheets: Vec<(String, Vec<Vec<String>>, bool)> = s.tables.iter().map(|(n, t)| (n.clone(), t.rows.clone(), false)).collect();
    if !s.pages.is_empty() {
        let mut rows = vec![vec!["Page".to_string(), "Source".into(), "Text".into()]];
        for p in &s.pages {
            for line in p.text.lines().filter(|l| !l.is_empty()) {
                let source = if p.source == TextSource::Ocr { "OCR" } else { "PDF" };
                rows.push(vec![(p.index + 1).to_string(), source.into(), line.into()]);
            }
        }
        sheets.push(("Text".into(), rows, true));
    }
    for (name, values) in &s.sections {
        sheets.push((name.to_string(), section_rows(values), true));
    }
    if sheets.is_empty() {
        return Err("nothing selected can be written to a spreadsheet".into());
    }
    let err = |e: rust_xlsxwriter::XlsxError| e.to_string();
    for (name, rows, header) in sheets {
        let sheet = book.add_worksheet();
        let short: String = name.chars().filter(|c| !"[]:*?/\\".contains(*c)).take(28).collect();
        sheet.set_name(sanitize::unique(&short, &mut used)).map_err(err)?;
        if rows.len() > 1_048_576 {
            return Err(format!("{name} has more rows than a spreadsheet can hold; export CSV or TXT instead"));
        }
        for (r, row) in rows.iter().enumerate() {
            for (c, cell) in row.iter().enumerate().take(16_384) {
                // Cells are always written as strings, never as formulas.
                let cell: String = cell.chars().take(32_767).collect();
                let c = c as u16;
                if header && r == 0 {
                    sheet.write_string_with_format(r as u32, c, &cell, &bold).map_err(err)?;
                } else {
                    sheet.write_string(r as u32, c, &cell).map_err(err)?;
                }
            }
        }
        sheet.autofit();
    }
    book.save_to_buffer().map_err(err)
}

/// Image bytes converted to PNG or JPEG.
pub fn convert_image(item: &ImageItem, format: &str) -> Result<Vec<u8>, String> {
    let source = if (format == "png" && item.ext == "png") || (format == "jpeg" && item.ext == "jpg") { &item.file } else { &item.preview };
    let same = (format == "png" && source.ends_with(".png")) || (format == "jpeg" && source.ends_with(".jpg"));
    if same {
        return std::fs::read(source).map_err(|e| e.to_string());
    }
    let img = image::open(source).map_err(|e| e.to_string())?;
    let mut out = std::io::Cursor::new(Vec::new());
    if format == "jpeg" {
        // JPEG has no transparency, so flatten onto white.
        let mut rgba = img.to_rgba8();
        for p in rgba.pixels_mut() {
            let a = p.0[3] as u32;
            for i in 0..3 {
                p.0[i] = ((p.0[i] as u32 * a + 255 * (255 - a)) / 255) as u8;
            }
            p.0[3] = 255;
        }
        image::DynamicImage::ImageRgba8(rgba).to_rgb8().write_to(&mut out, image::ImageFormat::Jpeg)
    } else {
        img.write_to(&mut out, image::ImageFormat::Png)
    }
    .map_err(|e| e.to_string())?;
    Ok(out.into_inner())
}

/// What to put on the system clipboard for a selection.
#[derive(Debug)]
pub enum Clip {
    /// A single image, pasted as a real bitmap.
    Image { width: u32, height: u32, rgba: Vec<u8> },
    Rich { html: String, text: String },
    /// Attachments are copied as files.
    Files(Vec<PathBuf>),
}

/// (width, height, RGBA bytes) of an image file.
pub fn load_rgba(path: &Path) -> Result<(u32, u32, Vec<u8>), String> {
    let img = image::open(path).map_err(|e| e.to_string())?.into_rgba8();
    Ok((img.width(), img.height(), img.into_raw()))
}

/// `scratch` receives copies of attachments under their sanitized names.
pub fn clipboard(store: &Store, items: &[ItemRef], scratch: &Path) -> Result<Clip, String> {
    if items.is_empty() {
        return Err("nothing is selected".into());
    }
    let s = select(store, items);
    let kinds: HashSet<&str> = items.iter().map(|i| i.kind.as_str()).collect();
    let only = |k: &str| kinds.len() == 1 && kinds.contains(k);
    let none = || "there is nothing to copy".to_string();

    if only("image") && s.images.len() == 1 {
        let img = image::open(&s.images[0].1.preview).map_err(|e| e.to_string())?.into_rgba8();
        return Ok(Clip::Image { width: img.width(), height: img.height(), rgba: img.into_raw() });
    }
    if only("table") {
        if s.tables.is_empty() {
            return Err(none());
        }
        let (html, text) = table_clipboard(&s.tables.iter().map(|t| t.1).collect::<Vec<_>>());
        return Ok(Clip::Rich { html, text });
    }
    if only("attachment") {
        std::fs::create_dir_all(scratch).map_err(|e| e.to_string())?;
        let files: Vec<PathBuf> = s
            .attachments
            .iter()
            .map(|a| {
                let to = scratch.join(&a.name);
                std::fs::copy(&a.file, &to).map(|_| to).map_err(|e| e.to_string())
            })
            .collect::<Result<_, _>>()?;
        return if files.is_empty() { Err(none()) } else { Ok(Clip::Files(files)) };
    }

    let mut html = String::new();
    let mut text = Vec::new();
    if !s.pages.is_empty() && kinds.contains("text") {
        let t = text_of(&s.pages);
        html += &format!("<pre>{}</pre>", escape_html(&t));
        text.push(t);
    }
    if !s.tables.is_empty() && kinds.contains("table") {
        let (h, t) = table_clipboard(&s.tables.iter().map(|t| t.1).collect::<Vec<_>>());
        html += &h;
        text.push(t);
    }
    if kinds.contains("image") {
        for (name, img) in &s.images {
            let data = convert_image(img, "png")?;
            let b64 = base64::Engine::encode(&base64::engine::general_purpose::STANDARD, data);
            html += &format!("<img alt=\"{}\" width=\"{}\" src=\"data:image/png;base64,{b64}\">", escape_html(name), img.width);
            text.push(name.clone());
        }
    }
    if kinds.contains("attachment") {
        for a in &s.attachments {
            html += &format!("<p>{}</p>", escape_html(&a.name));
            text.push(a.name.clone());
        }
    }
    for (name, values) in &s.sections {
        if kinds.contains(name) {
            let rows = section_rows(values);
            let table = Table { rows, ..Default::default() };
            let (h, t) = table_clipboard(&[&table]);
            // A single entry pastes as its values, without the header row.
            let t = if values.len() == 1 { t.split_once('\n').map_or(t.clone(), |x| x.1.to_string()) } else { t };
            html += &h;
            text.push(t);
        }
    }
    if text.is_empty() {
        return Err(none());
    }
    Ok(Clip::Rich { html: format!("<meta charset=\"utf-8\">{html}"), text: text.join("\n\n") })
}

pub struct OutFile {
    /// Relative path with forward slashes.
    pub name: String,
    pub data: Vec<u8>,
    pub kind: &'static str,
    pub page: Option<u32>,
}

fn file(name: impl Into<String>, data: Vec<u8>, kind: &'static str, page: Option<u32>) -> OutFile {
    OutFile { name: name.into(), data, kind, page: page.map(|p| p + 1) }
}

fn image_files(s: &Selected, format: &str, prefix: &str, failures: &mut Vec<Failure>) -> Vec<OutFile> {
    let mut out = Vec::new();
    for (name, img) in &s.images {
        let (data, name) = if format == "original" {
            (std::fs::read(&img.file).map_err(|e| e.to_string()), name.clone())
        } else {
            let ext = if format == "jpeg" { "jpg" } else { "png" };
            (convert_image(img, format), format!("{}.{ext}", name.rsplit_once('.').map_or(name.as_str(), |x| x.0)))
        };
        match data {
            Ok(d) => out.push(file(format!("{prefix}{name}"), d, "image", img.page)),
            Err(e) => failures.push(Failure::new(img.page, format!("export of {name}"), e)),
        }
    }
    out
}

fn attachment_files(s: &Selected, prefix: &str, failures: &mut Vec<Failure>) -> Vec<OutFile> {
    let mut out = Vec::new();
    for a in &s.attachments {
        match std::fs::read(&a.file) {
            Ok(d) => out.push(file(format!("{prefix}{}", a.name), d, "attachment", None)),
            Err(e) => failures.push(Failure::new(None, format!("export of {}", a.name), e)),
        }
    }
    out
}

fn csv_files(s: &Selected, prefix: &str) -> Vec<OutFile> {
    // The byte order mark makes Excel read the file as UTF-8.
    let bom = |t: String| format!("\u{feff}{t}").into_bytes();
    let mut out: Vec<OutFile> = s.tables.iter().map(|(n, t)| file(format!("{prefix}{n}.csv"), bom(csv(&t.rows)), "table", Some(t.page))).collect();
    out.extend(s.sections.iter().map(|(n, v)| file(format!("{prefix}{n}.csv"), bom(csv(&section_rows(v))), "data", None)));
    out
}

/// Formats that always produce exactly one file.
pub fn is_single_file(format: &str) -> bool {
    matches!(format, "txt" | "md" | "json" | "xlsx" | "zip")
}

#[derive(Debug, Serialize)]
pub struct Report {
    pub files: Vec<PathBuf>,
    /// Everything that could not be extracted or exported.
    pub failures: Vec<Failure>,
    pub missing_pages: Vec<u32>,
}

fn build(store: &Store, items: &[ItemRef], format: &str, failures: &mut Vec<Failure>) -> Result<Vec<OutFile>, String> {
    let s = select(store, items);
    let stem = sanitize::file_name(store.info.file_name.trim_end_matches(".pdf"));
    Ok(match format {
        "txt" => {
            if s.pages.is_empty() {
                return Err("no page text is selected".into());
            }
            vec![file(format!("{stem}.txt"), text_of(&s.pages).into_bytes(), "text", None)]
        }
        "md" => vec![file(format!("{stem}.md"), markdown(&s, false).into_bytes(), "text", None)],
        "json" => vec![file(format!("{stem}.json"), json_of(store, &s).into_bytes(), "data", None)],
        "xlsx" => vec![file(format!("{stem}.xlsx"), xlsx(&s)?, "data", None)],
        "csv" => csv_files(&s, ""),
        "png" | "jpeg" | "original" => {
            let mut v = image_files(&s, format, "", failures);
            if format == "original" {
                v.extend(attachment_files(&s, "", failures));
            }
            v
        }
        "zip" => {
            let mut v = Vec::new();
            if !s.pages.is_empty() {
                v.push(file("text/all.txt", text_of(&s.pages).into_bytes(), "text", None));
                for p in &s.pages {
                    v.push(file(format!("text/p{:04}.txt", p.index + 1), text_of(&[p]).into_bytes(), "text", Some(p.index)));
                }
            }
            v.extend(image_files(&s, "original", "images/", failures));
            v.extend(csv_files(&s, "tables/"));
            v.extend(attachment_files(&s, "attachments/", failures));
            if !s.tables.is_empty() {
                v.push(file("tables.xlsx", xlsx(&Selected { pages: vec![], images: vec![], tables: s.tables.clone(), attachments: vec![], sections: vec![] })?, "data", None));
            }
            v.push(file("document.md", markdown(&s, true).into_bytes(), "text", None));
            v.push(file("document.json", json_of(store, &s).into_bytes(), "data", None));
            v
        }
        other => return Err(format!("unknown export format {other}")),
    })
}

fn zip_bytes(store: &Store, files: &[OutFile], failures: &[Failure], whole: bool) -> Result<Vec<u8>, String> {
    let missing: Vec<u32> = store.missing_pages().iter().map(|p| p + 1).collect();
    let listed: Vec<Value> = files
        .iter()
        .map(|f| {
            let hash: String = Sha256::digest(&f.data).iter().map(|b| format!("{b:02x}")).collect();
            json!({ "path": f.name, "kind": f.kind, "page": f.page, "size": f.data.len(), "sha256": hash })
        })
        .collect();
    let manifest = json!({
        "source": store.info.file_name,
        "page_count": store.info.page_count,
        "scope": if whole { "all" } else { "selection" },
        "complete": whole && failures.is_empty() && missing.is_empty() && store.objects.is_some(),
        "pages_not_extracted": missing,
        "failures": failures,
        "files": listed,
    });
    let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    let options = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated).large_file(false);
    let err = |e: zip::result::ZipError| e.to_string();
    let manifest = serde_json::to_vec_pretty(&manifest).map_err(|e| e.to_string())?;
    for (name, data) in files.iter().map(|f| (f.name.as_str(), &f.data)).chain([("manifest.json", &manifest)]) {
        zip.start_file(name, options).map_err(err)?;
        zip.write_all(data).map_err(|e| e.to_string())?;
    }
    Ok(zip.finish().map_err(err)?.into_inner())
}

/// Writes without replacing existing files, adding " (2)" and so on.
fn write_new(dir: &Path, name: &str, data: &[u8]) -> Result<PathBuf, String> {
    let (stem, ext) = name.rsplit_once('.').map_or((name, String::new()), |(a, b)| (a, format!(".{b}")));
    for n in 1..10_000 {
        let candidate = if n == 1 { name.to_string() } else { format!("{stem} ({n}){ext}") };
        let path = dir.join(candidate);
        match std::fs::OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(mut f) => return f.write_all(data).map(|_| path).map_err(|e| e.to_string()),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(format!("cannot write {}: {e}", path.display())),
        }
    }
    Err("too many files with the same name".into())
}

/// `dest` is a file path for single-file formats (the user confirmed it in a save
/// dialog) and a folder otherwise.
pub fn export(store: &Store, items: &[ItemRef], format: &str, dest: &Path) -> Result<Report, String> {
    let mut export_failures = Vec::new();
    let files = build(store, items, format, &mut export_failures)?;
    let mut failures = store.failures();
    failures.extend(export_failures);
    if files.is_empty() {
        return Err("nothing selected can be exported in this format".into());
    }
    let written = if format == "zip" {
        std::fs::write(dest, zip_bytes(store, &files, &failures, items.is_empty())?).map_err(|e| e.to_string())?;
        vec![dest.to_path_buf()]
    } else if is_single_file(format) {
        std::fs::write(dest, &files[0].data).map_err(|e| e.to_string())?;
        vec![dest.to_path_buf()]
    } else {
        std::fs::create_dir_all(dest).map_err(|e| e.to_string())?;
        files.iter().map(|f| write_new(dest, &f.name, &f.data)).collect::<Result<_, _>>()?
    };
    Ok(Report { files: written, failures, missing_pages: store.missing_pages() })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formulas_are_neutralised_but_numbers_are_not() {
        assert_eq!(guard("=HYPERLINK(\"x\")"), "'=HYPERLINK(\"x\")");
        assert_eq!(guard("+cmd|x"), "'+cmd|x");
        assert_eq!(guard("-12.50"), "-12.50");
        assert_eq!(csv(&[vec!["a,b".into(), "say \"hi\"".into()]]), "\"a,b\",\"say \"\"hi\"\"\"\r\n");
    }
}
