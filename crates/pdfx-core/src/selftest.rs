//! Feature checks that run against the sample PDFs. `cargo test` runs them one by one and
//! an installed app runs all of them with `--selftest`, so installers are verified with
//! the components they actually bundle.
use crate::engine::{Engine, Launcher, RESTRICTED};
use crate::export::{self, ItemRef};
use crate::model::*;
use crate::pdf::ERR_PASSWORD;
use std::collections::HashMap;
use std::io::Read;
use std::path::{Path, PathBuf};

pub type Check = fn(&Env) -> Result<(), String>;

pub struct Env {
    pub launcher: Launcher,
    pub fixtures: PathBuf,
    pub out: PathBuf,
}

macro_rules! ensure {
    ($cond:expr, $($msg:tt)+) => {
        if !$cond {
            return Err(format!($($msg)+));
        }
    };
}

impl Env {
    fn open(&self, name: &str, password: Option<&str>) -> Result<Engine, String> {
        let engine = Engine::new(self.launcher.clone());
        engine.open(&self.fixtures.join(name), password.map(String::from))?;
        Ok(engine)
    }
    fn all(&self, name: &str) -> Result<Engine, String> {
        let engine = self.open(name, None)?;
        engine.extract_all(true, &|_, _| {})?;
        Ok(engine)
    }
    fn dest(&self, name: &str) -> Result<PathBuf, String> {
        let p = self.out.join(name);
        std::fs::create_dir_all(&self.out).map_err(|e| e.to_string())?;
        if p.is_dir() {
            std::fs::remove_dir_all(&p).map_err(|e| e.to_string())?;
        }
        Ok(p)
    }
}

pub fn read_zip(path: &Path) -> Result<HashMap<String, Vec<u8>>, String> {
    let mut zip = zip::ZipArchive::new(std::fs::File::open(path).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
    let mut out = HashMap::new();
    for i in 0..zip.len() {
        let mut f = zip.by_index(i).map_err(|e| e.to_string())?;
        let mut data = Vec::new();
        f.read_to_end(&mut data).map_err(|e| e.to_string())?;
        out.insert(f.name().to_string(), data);
    }
    Ok(out)
}

fn png(path: &str) -> Result<image::DynamicImage, String> {
    image::open(path).map_err(|e| format!("{path}: {e}"))
}

pub fn multicolumn(env: &Env) -> Result<(), String> {
    let e = env.all("multicolumn.pdf")?;
    let text = e.page(0, false)?.text;
    let pos = |s: &str| text.find(s).ok_or_else(|| format!("missing {s:?} in:\n{text}"));
    ensure!(pos("Full Width Title")? < pos("Alpha01")?, "title is not first");
    ensure!(pos("Alpha20")? < pos("Omega01")?, "columns are interleaved:\n{text}");
    for i in 1..20 {
        ensure!(pos(&format!("Alpha{i:02}"))? < pos(&format!("Alpha{:02}", i + 1))?, "left column out of order");
    }
    ensure!(e.page(0, false)?.tables.is_empty(), "prose columns were mistaken for a table");
    Ok(())
}

pub fn document_objects(env: &Env) -> Result<(), String> {
    let e = env.all("multicolumn.pdf")?;
    let o = e.objects()?;
    let meta = |k: &str| o.metadata.iter().find(|m| m.0 == k).map(|m| m.1.as_str());
    ensure!(meta("Title") == Some("Two Column Report"), "metadata: {:?}", o.metadata);
    let titles: Vec<_> = o.bookmarks.iter().map(|b| (b.title.as_str(), b.page)).collect();
    ensure!(titles == [("Introduction", Some(0)), ("Details", Some(1))], "bookmarks: {titles:?}");
    ensure!(o.links.iter().any(|l| l.url.as_deref() == Some("https://example.com/report")), "URL link: {:?}", o.links);
    ensure!(o.links.iter().any(|l| l.target_page == Some(1)), "internal link: {:?}", o.links);
    ensure!(o.annotations.iter().any(|a| a.contents.contains("double-check") && a.author == "Reviewer"), "annotation: {:?}", o.annotations);
    ensure!(o.fonts.iter().any(|f| f.name == "Helvetica" && !f.embedded), "fonts: {:?}", o.fonts);
    ensure!(o.failures.is_empty(), "failures: {:?}", o.failures);
    Ok(())
}

pub fn search(env: &Env) -> Result<(), String> {
    let e = env.all("multicolumn.pdf")?;
    let hits = e.search("QUETZAL bird")?;
    ensure!(hits.len() == 1 && hits[0].page == 1, "hits: {hits:?}");
    ensure!(e.search("not in this file")?.is_empty(), "false positive");
    Ok(())
}

pub fn scanned_pages_use_ocr(env: &Env) -> Result<(), String> {
    let e = env.all("scanned.pdf")?;
    let p = e.page(0, false)?;
    ensure!(p.scanned && p.source == TextSource::Ocr, "not treated as a scan: {:?} {:?}", p.source, p.failures);
    ensure!(p.text.contains("quick brown fox") && p.text.contains("48213"), "OCR text:\n{}", p.text);
    let dest = env.dest("scanned.txt")?;
    export::export(&e.snapshot()?, &[], "txt", &dest)?;
    let out = std::fs::read_to_string(dest).map_err(|e| e.to_string())?;
    ensure!(out.starts_with("[OCR output]"), "OCR text is not labelled");
    Ok(())
}

pub fn watermarks_are_left_out(env: &Env) -> Result<(), String> {
    for (file, source) in [("watermark.pdf", TextSource::Pdf), ("watermark-scan.pdf", TextSource::Ocr)] {
        let e = env.all(file)?;
        let p = e.page(0, false)?;
        ensure!(p.source == source, "{file}: {:?} {:?}", p.source, p.failures);
        ensure!(!p.text.contains("UNOFFICIAL") && !p.text.contains("TRANSCRIPT"), "{file}: watermark in text:\n{}", p.text);
        ensure!(source == TextSource::Ocr || p.watermark == "UNOFFICIAL TRANSCRIPT", "{file}: watermark not reported: {:?}", p.watermark);
        let rows = &p.tables.first().ok_or_else(|| format!("{file}: no table:\n{}", p.text))?.rows;
        let grades: Vec<&str> = rows.iter().filter_map(|r| r.last().map(String::as_str)).collect();
        ensure!(grades == ["Grade", "A", "A-", "B", "A"], "{file}: grades: {rows:?}");
    }
    Ok(())
}

pub fn tables_are_detected_edited_and_exported(env: &Env) -> Result<(), String> {
    let e = env.all("tables.pdf")?;
    let p = e.page(0, false)?;
    let ruled = p.tables.iter().find(|t| t.method == "ruled").ok_or_else(|| format!("no ruled table: {:?}", p.tables))?;
    ensure!(ruled.rows.len() == 4 && ruled.rows[0] == ["Item", "Quantity", "Price"], "ruled rows: {:?}", ruled.rows);
    ensure!(ruled.rows[1] == ["Widget, large", "4", "9.50"], "ruled row: {:?}", ruled.rows[1]);
    let free = p.tables.iter().find(|t| t.method == "aligned").ok_or_else(|| format!("no borderless table: {:?}", p.tables))?;
    ensure!(free.rows.len() == 4 && free.rows[3] == ["Cairo", "Egypt", "EG"], "borderless rows: {:?}", free.rows);

    let (html, tsv) = export::table_clipboard(&[ruled]);
    ensure!(html.contains("<td>Widget, large</td>") && tsv.contains("Widget, large\t4\t9.50"), "clipboard: {tsv}");
    ensure!(tsv.contains("'=SUM(A1)") && tsv.contains("\t-3\t"), "formula guard: {tsv}");

    let mut rows = ruled.rows.clone();
    rows[2][0] = "Corrected".into();
    let index = p.tables.iter().position(|t| t.method == "ruled").unwrap_or(0);
    e.set_table(0, index, rows)?;
    let item = [ItemRef::new("table", Some(0), Some(index as u32))];
    let dir = env.dest("tables-csv")?;
    let report = export::export(&e.snapshot()?, &item, "csv", &dir)?;
    let csv = std::fs::read_to_string(&report.files[0]).map_err(|e| e.to_string())?;
    ensure!(report.files.len() == 1 && csv.contains("Corrected,12,1.25"), "csv: {csv}");
    let x = env.dest("tables.xlsx")?;
    export::export(&e.snapshot()?, &item, "xlsx", &x)?;
    let parts = read_zip(&x)?;
    let strings = String::from_utf8_lossy(parts.get("xl/sharedStrings.xml").ok_or("xlsx has no strings")?).into_owned();
    ensure!(strings.contains("Corrected") && strings.contains("=SUM(A1)"), "xlsx strings: {strings}");
    ensure!(!String::from_utf8_lossy(parts.get("xl/worksheets/sheet1.xml").ok_or("no sheet")?).contains("<f>"), "formula in xlsx");
    let region = e.table_in(0, ruled.rect)?;
    ensure!(region.rows.len() == 4, "boxed region: {:?}", region.rows);
    Ok(())
}

pub fn vector_region_renders_to_png(env: &Env) -> Result<(), String> {
    let e = env.open("tables.pdf", None)?;
    // The first red bar: x 100..140 and y 150..210 from the bottom of a 792 pt page.
    let path = e.region(0, Rect::new(110.0, 600.0, 130.0, 630.0), 288.0)?;
    let img = png(&path.to_string_lossy())?.to_rgb8();
    ensure!(img.dimensions() == (80, 120), "size {:?}", img.dimensions());
    ensure!(img.get_pixel(40, 60).0 == [255, 0, 0], "expected red, got {:?}", img.get_pixel(40, 60));
    ensure!(!e.render(0, 300)?.is_empty(), "page render is empty");
    Ok(())
}

pub fn images_keep_format_resolution_and_transparency(env: &Env) -> Result<(), String> {
    let e = env.all("images.pdf")?;
    let p = e.page(0, false)?;
    ensure!(p.failures.is_empty(), "failures: {:?}", p.failures);
    let by_size = |w, h| p.images.iter().find(|i| i.width == w && i.height == h).ok_or_else(|| format!("no {w}x{h} image: {:?}", p.images));
    let jpg = by_size(640, 480)?;
    let original = std::fs::read(env.fixtures.join("source.jpg")).map_err(|e| e.to_string())?;
    ensure!(jpg.ext == "jpg" && std::fs::read(&jpg.file).map_err(|e| e.to_string())? == original, "JPEG was not kept byte for byte");
    let alpha = by_size(200, 100)?;
    let img = png(&alpha.file)?.to_rgba8();
    ensure!(alpha.alpha && img.get_pixel(0, 0).0[3] == 0 && img.get_pixel(100, 50).0 == [0, 128, 255, 255], "transparency lost");
    by_size(30, 30)?; // inside a form XObject
    by_size(12, 12)?; // inline
    let mut alphas: Vec<u8> = Vec::new();
    for i in p.images.iter().filter(|i| i.width == 50) {
        alphas.push(png(&i.file)?.to_rgba8().get_pixel(25, 25).0[3]);
    }
    alphas.sort();
    ensure!(alphas == [60, 200], "images sharing a color layer were merged: {alphas:?}");
    let second = e.page(1, false)?;
    ensure!(second.images.len() == 1 && second.images[0].id == jpg.id, "shared image: {:?}", second.images);
    let dir = env.dest("images-png")?;
    let report = export::export(&e.snapshot()?, &[], "png", &dir)?;
    ensure!(report.files.len() == 6, "expected 6 unique images, got {:?}", report.files);
    let dir = env.dest("images-jpg")?;
    export::export(&e.snapshot()?, &[ItemRef::new("image", Some(0), None)], "jpeg", &dir)?;
    Ok(())
}

pub fn clipboard_payloads(env: &Env) -> Result<(), String> {
    use crate::export::Clip;
    let e = env.all("images.pdf")?;
    let store = e.snapshot()?;
    let index = store.pages[&0].images.iter().position(|i| i.width == 200).ok_or("image missing")?;
    let one = [ItemRef::new("image", Some(0), Some(index as u32))];
    match export::clipboard(&store, &one, &e.scratch()?)? {
        Clip::Image { width: 200, height: 100, rgba } => ensure!(rgba[3] == 0, "transparency lost on the clipboard"),
        other => return Err(format!("expected a bitmap, got {other:?}")),
    }
    match export::clipboard(&store, &[ItemRef::new("image", None, None)], &e.scratch()?)? {
        Clip::Rich { html, .. } => ensure!(html.matches("data:image/png").count() == 6, "expected 6 images in HTML"),
        other => return Err(format!("expected HTML, got {other:?}")),
    }
    ensure!(export::clipboard(&store, &[], &e.scratch()?).is_err(), "empty selection copied something");
    let e = env.all("attachments.pdf")?;
    match export::clipboard(&e.snapshot()?, &[ItemRef::new("attachment", None, Some(0))], &e.scratch()?)? {
        Clip::Files(f) => ensure!(f.len() == 1 && f[0].is_file(), "files: {f:?}"),
        other => return Err(format!("expected files, got {other:?}")),
    }
    Ok(())
}

pub fn rotated_pages(env: &Env) -> Result<(), String> {
    let e = env.all("rotated.pdf")?;
    ensure!(e.info().page_sizes[0] == (792.0, 612.0), "size {:?}", e.info().page_sizes);
    let p = e.page(0, false)?;
    ensure!(p.text.starts_with("First line on a rotated page"), "text: {:?}", p.text);
    let w = &p.words[0].rect;
    ensure!((w.x0 - 72.0).abs() < 2.0 && (w.y1 - 102.0).abs() < 6.0, "word box {w:?}");
    // The blue box spans x 72..172, y 462..512 on the displayed page.
    let img = png(&e.region(0, Rect::new(80.0, 470.0, 160.0, 500.0), 144.0)?.to_string_lossy())?.to_rgb8();
    ensure!(img.get_pixel(80, 30).0 == [0, 0, 255], "region is off: {:?}", img.get_pixel(80, 30));
    Ok(())
}

pub fn forms_are_read(env: &Env) -> Result<(), String> {
    let o = env.all("forms.pdf")?.objects()?;
    let field = |n: &str| o.forms.iter().find(|f| f.name == n).ok_or_else(|| format!("no field {n}: {:?}", o.forms));
    ensure!(field("full_name")?.value == "Ada Lovelace", "text value");
    ensure!(field("subscribe")?.value == "Yes" && field("subscribe")?.kind == "checkbox", "checkbox: {:?}", field("subscribe")?);
    ensure!(field("colour")?.value == "Green" && field("colour")?.options.len() == 3, "choice: {:?}", field("colour")?);
    Ok(())
}

pub fn attachments_are_sanitized_and_signatures_listed(env: &Env) -> Result<(), String> {
    let e = env.all("attachments.pdf")?;
    let o = e.objects()?;
    let names: Vec<&str> = o.attachments.iter().map(|a| a.name.as_str()).collect();
    ensure!(names.contains(&"data.csv") && names.contains(&"evil_name.sh"), "names: {names:?}");
    let dir = env.dest("attachments")?;
    let report = export::export(&e.snapshot()?, &[ItemRef::new("attachment", None, None)], "original", &dir)?;
    ensure!(report.files.len() == 2 && report.files.iter().all(|f| f.parent() == Some(dir.as_path())), "escaped the folder: {:?}", report.files);
    #[cfg(unix)]
    for f in &report.files {
        use std::os::unix::fs::PermissionsExt;
        ensure!(std::fs::metadata(f).map_err(|e| e.to_string())?.permissions().mode() & 0o111 == 0, "attachment is executable");
    }
    let s = o.signatures.first().ok_or("no signature")?;
    ensure!(s.signer == "Grace Hopper" && s.reason == "Approval" && s.date.starts_with("2024-03-05"), "signature: {s:?}");
    ensure!(!s.covers_whole_file && s.status.contains("Not cryptographically verified"), "status: {s:?}");
    ensure!(o.metadata.iter().any(|m| m.0 == "JavaScript"), "JavaScript was not reported");
    Ok(())
}

pub fn encrypted_files_need_the_password(env: &Env) -> Result<(), String> {
    for name in ["encrypted.pdf", "encrypted-aes128.pdf"] {
        for wrong in [None, Some("nope")] {
            let err = env.open(name, wrong).err().ok_or("opened without the password")?;
            ensure!(err == ERR_PASSWORD, "{name}: unexpected error {err}");
        }
        for password in ["secret", "owner"] {
            let e = env.open(name, Some(password))?;
            e.extract_all(false, &|_, _| {})?;
            ensure!(e.page(0, false)?.text.contains("Alpha01"), "{name}: no text with {password}");
            let o = e.objects()?;
            ensure!(o.metadata.iter().any(|m| m.1 == "Two Column Report"), "{name}: metadata not decrypted {:?} {:?}", o.metadata, e.failures());
        }
    }
    Ok(())
}

pub fn copy_restrictions_are_respected(env: &Env) -> Result<(), String> {
    let e = env.open("restricted.pdf", None)?;
    ensure!(!e.info().permissions.can_extract, "restriction not detected");
    ensure!(!e.render(0, 200)?.is_empty(), "viewing should still work");
    ensure!(e.page(0, false).err().as_deref() == Some(RESTRICTED), "text was extracted");
    ensure!(e.extract_all(false, &|_, _| {}).err().as_deref() == Some(RESTRICTED), "extract all ran");
    ensure!(e.region(0, Rect::new(0.0, 0.0, 50.0, 50.0), 150.0).is_err(), "region export ran");
    let owner = env.open("restricted.pdf", Some("owner"))?;
    ensure!(owner.page(0, false)?.text.contains("Alpha01"), "owner password should unlock");
    Ok(())
}

pub fn damaged_files_never_crash(env: &Env) -> Result<(), String> {
    ensure!(env.open("garbage.pdf", None).is_err(), "garbage opened");
    let e = env.all("truncated.pdf")?;
    ensure!(e.page(0, false)?.text.contains("Alpha01"), "truncated file was not recovered");

    let e = env.all("broken-page.pdf")?;
    for i in [0, 2] {
        ensure!(e.page(i, false)?.text.contains("Healthy text"), "healthy page {i} lost");
    }
    let failures = e.failures();
    ensure!(failures.iter().any(|f| f.page == Some(1)), "damage on page 2 was silent: {failures:?}");
    let zip = env.dest("broken.zip")?;
    export::export(&e.snapshot()?, &[], "zip", &zip)?;
    let manifest: serde_json::Value = serde_json::from_slice(&read_zip(&zip)?["manifest.json"]).map_err(|e| e.to_string())?;
    ensure!(manifest["complete"] == false && !manifest["failures"].as_array().map_or(true, Vec::is_empty), "manifest: {manifest}");
    Ok(())
}

pub fn every_export_format(env: &Env) -> Result<(), String> {
    let e = env.all("multicolumn.pdf")?;
    for format in ["txt", "md", "json", "xlsx", "zip"] {
        let dest = env.dest(&format!("multi.{format}"))?;
        export::export(&e.snapshot()?, &[], format, &dest)?;
        ensure!(std::fs::metadata(&dest).map_err(|e| e.to_string())?.len() > 100, "{format} is empty");
    }
    let zip = read_zip(&env.dest("multi.zip")?)?;
    let manifest: serde_json::Value = serde_json::from_slice(&zip["manifest.json"]).map_err(|e| e.to_string())?;
    ensure!(manifest["complete"] == true, "manifest: {manifest}");
    for f in manifest["files"].as_array().ok_or("no file list")? {
        let name = f["path"].as_str().unwrap_or_default();
        ensure!(zip.get(name).map(Vec::len) == f["size"].as_u64().map(|s| s as usize), "{name} does not match the manifest");
    }
    let dir = env.dest("multi-csv")?;
    let report = export::export(&e.snapshot()?, &[ItemRef::new("bookmarks", None, None)], "csv", &dir)?;
    ensure!(report.files.len() == 1, "csv: {:?}", report.files);
    Ok(())
}

pub fn large_documents_report_progress_and_cancel(env: &Env) -> Result<(), String> {
    use std::sync::atomic::{AtomicU32, Ordering};
    let e = env.open("large.pdf", None)?;
    ensure!(e.info().page_count == 1200, "page count {}", e.info().page_count);
    let seen = AtomicU32::new(0);
    let summary = e.extract_all(false, &|done, _| {
        seen.store(done, Ordering::SeqCst);
        if done == 25 {
            e.cancel();
        }
    })?;
    ensure!(summary.cancelled && summary.pages_done == 25, "cancel: {summary:?}");
    ensure!(summary.failures.is_empty(), "cancel recorded failures: {:?}", summary.failures);
    ensure!(e.page(1199, false)?.text.contains("Page number 1200"), "random access failed");
    let summary = e.extract_all(false, &|_, _| {})?;
    ensure!(!summary.cancelled && summary.pages_done == 1200, "resume: {} pages", summary.pages_done);
    Ok(())
}

pub const CHECKS: &[(&str, Check)] = &[
    ("multi-column reading order", multicolumn),
    ("metadata, bookmarks, links, annotations, fonts", document_objects),
    ("search", search),
    ("OCR of scanned pages", scanned_pages_use_ocr),
    ("watermarked pages", watermarks_are_left_out),
    ("tables: detect, edit, copy, export", tables_are_detected_edited_and_exported),
    ("vector region to PNG", vector_region_renders_to_png),
    ("images: format, resolution, transparency", images_keep_format_resolution_and_transparency),
    ("clipboard contents", clipboard_payloads),
    ("form fields", forms_are_read),
    ("rotated pages", rotated_pages),
    ("attachments and signatures", attachments_are_sanitized_and_signatures_listed),
    ("password-protected files", encrypted_files_need_the_password),
    ("copy restrictions", copy_restrictions_are_respected),
    ("damaged files", damaged_files_never_crash),
    ("all export formats", every_export_format),
    ("1200 pages, progress and cancel", large_documents_report_progress_and_cancel),
];

/// Runs every check and returns the number that failed.
pub fn run_all(env: &Env, mut log: impl FnMut(String)) -> usize {
    let mut failed = 0;
    for (name, check) in CHECKS {
        match check(env) {
            Ok(()) => log(format!("PASS  {name}")),
            Err(e) => {
                failed += 1;
                log(format!("FAIL  {name}: {e}"));
            }
        }
    }
    log(format!("{} passed, {failed} failed", CHECKS.len() - failed));
    failed
}
