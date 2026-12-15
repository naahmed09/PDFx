//! One open document: PDFium for rendering, text and page objects; lopdf for the rest.
use crate::images;
use crate::layout::{self, Glyph};
use crate::model::*;
use crate::ocr::Ocr;
use crate::tables::{self, Line};
use crate::watermark::{self, Style};
use image::DynamicImage;
use pdfium_render::prelude::*;
use std::collections::HashSet;
use std::path::{Path, PathBuf};

pub const ERR_PASSWORD: &str = "PASSWORD";
/// Largest rendered bitmap, about 200 MB.
const MAX_RENDER_PIXELS: f32 = 50_000_000.0;

pub fn bind_pdfium(dir: &Path) -> Result<&'static Pdfium, String> {
    let lib = Pdfium::pdfium_platform_library_name_at_path(dir);
    let bindings = Pdfium::bind_to_library(&lib).map_err(|e| format!("cannot load PDFium from {}: {e}", lib.display()))?;
    Ok(Box::leak(Box::new(Pdfium::new(bindings))))
}

/// (encrypted, copying allowed). PDFium's permission bits are read directly: copying is
/// bit 5 of the flags, and every bit is set when the owner password was given.
fn permissions(doc: &PdfDocument, bytes: &[u8], password: Option<&str>) -> Result<(bool, bool), String> {
    const COPY: u32 = 1 << 4;
    let api = doc.bindings();
    // SAFETY: the handle is checked for null, used only here and closed before returning,
    // while `bytes` outlives it.
    unsafe {
        let handle = api.FPDF_LoadMemDocument64(bytes, password);
        if handle.is_null() {
            return Err("cannot read the document's permissions".into());
        }
        let encrypted = api.FPDF_GetSecurityHandlerRevision(handle) >= 0;
        let flags = api.FPDF_GetDocPermissions(handle) as u32;
        api.FPDF_CloseDocument(handle);
        Ok((encrypted, !encrypted || flags & COPY != 0))
    }
}

pub struct Session {
    doc: PdfDocument<'static>,
    objects: Option<lopdf::Document>,
    index: images::Index,
    file_len: u64,
    out: PathBuf,
    pub info: DocInfo,
}

fn load_objects(bytes: &[u8], password: Option<&str>) -> Result<lopdf::Document, String> {
    // Parser panics on hostile input are contained here.
    std::panic::catch_unwind(|| {
        let password = password.unwrap_or("");
        let with_password = lopdf::LoadOptions { password: Some(password.to_string()), ..Default::default() };
        let mut doc = lopdf::Document::load_mem_with_options(bytes, with_password)
            .or_else(|_| lopdf::Document::load_mem(bytes))
            .map_err(|e| e.to_string())?;
        if doc.is_encrypted() {
            doc.decrypt(password).map_err(|e| e.to_string())?;
        }
        if doc.get_pages().is_empty() {
            return Err("no pages found".to_string());
        }
        Ok(doc)
    })
    .unwrap_or_else(|_| Err("the object parser crashed".into()))
}

impl Session {
    pub fn open(pdfium: &'static Pdfium, path: &Path, password: Option<&str>, out: &Path) -> Result<Session, String> {
        let bytes = std::fs::read(path).map_err(|e| format!("cannot read file: {e}"))?;
        let file_len = bytes.len() as u64;
        let doc = pdfium.load_pdf_from_byte_vec(bytes.clone(), password).map_err(|e| match e {
            PdfiumError::PdfiumLibraryInternalError(PdfiumInternalError::PasswordError) => ERR_PASSWORD.to_string(),
            other => format!("This file is not a readable PDF ({other})."),
        })?;

        let mut failures = Vec::new();
        let objects = match load_objects(&bytes, password) {
            Ok(d) => {
                if d.xref_recovery == Some(lopdf::xref::XrefRecovery::Reconstructed) {
                    failures.push(Failure::new(None, "file structure", "the file is damaged; it was rebuilt and some objects may be missing"));
                }
                Some(d)
            }
            Err(first) => {
                // PDFium can repair files that lopdf rejects; parse its repaired copy.
                match doc.save_to_bytes().map_err(|e| e.to_string()).and_then(|b| load_objects(&b, password)) {
                    Ok(d) => {
                        failures.push(Failure::new(None, "file structure", format!("damaged and repaired: {first}")));
                        Some(d)
                    }
                    Err(e) => {
                        failures.push(Failure::new(None, "object data (metadata, forms, attachments, original images)", e));
                        None
                    }
                }
            }
        };
        let index = objects.as_ref().map(images::Index::build).unwrap_or_default();

        let count = doc.pages().len() as u32;
        if count == 0 {
            return Err("This file is not a readable PDF (it has no pages).".into());
        }
        let page_sizes = (0..count)
            .map(|i| match doc.pages().page_size(i as i32) {
                Ok(r) => (r.width().value, r.height().value),
                Err(e) => {
                    failures.push(Failure::new(Some(i), "page size", e));
                    (612.0, 792.0)
                }
            })
            .collect();
        let (encrypted, can_extract) = permissions(&doc, &bytes, password)?;
        std::fs::create_dir_all(out).map_err(|e| e.to_string())?;
        let info = DocInfo {
            file_name: path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
            page_count: count,
            page_sizes,
            permissions: Permissions { encrypted, can_extract },
            failures,
        };
        Ok(Session { doc, objects, index, file_len, out: out.to_path_buf(), info })
    }

    fn page(&self, index: u32) -> Result<PdfPage<'static>, String> {
        if index >= self.info.page_count {
            return Err("no such page".into());
        }
        self.doc.pages().get(index as i32).map_err(|e| format!("page could not be loaded: {e}"))
    }

    fn bitmap(&self, page: &PdfPage, scale: f32) -> Result<DynamicImage, String> {
        let (w, h) = (page.width().value, page.height().value);
        let scale = scale.min((MAX_RENDER_PIXELS / (w * h).max(1.0)).sqrt());
        let config = PdfRenderConfig::new().set_target_size((w * scale).round().max(1.0) as i32, (h * scale).round().max(1.0) as i32);
        let bitmap = page.render_with_config(&config).map_err(|e| e.to_string())?;
        bitmap.as_image().map_err(|e| e.to_string())
    }

    /// Renders a page to a PNG `width` pixels wide.
    pub fn render(&self, index: u32, width: u32) -> Result<PathBuf, String> {
        let page = self.page(index)?;
        let img = self.bitmap(&page, width.clamp(16, 6000) as f32 / page.width().value.max(1.0))?;
        let path = self.out.join(format!("page-{index}-{width}.png"));
        img.to_rgb8().save(&path).map_err(|e| e.to_string())?;
        Ok(path)
    }

    /// Renders part of a page at high resolution.
    pub fn region(&self, index: u32, rect: Rect, dpi: f32) -> Result<PathBuf, String> {
        let page = self.page(index)?;
        let (pw, ph) = (page.width().value, page.height().value);
        let r = Rect::new(rect.x0.clamp(0.0, pw), rect.y0.clamp(0.0, ph), rect.x1.clamp(0.0, pw), rect.y1.clamp(0.0, ph));
        if r.width() < 1.0 || r.height() < 1.0 {
            return Err("the selected region is empty".into());
        }
        let scale = (dpi.clamp(72.0, 1200.0) / 72.0).min((MAX_RENDER_PIXELS / (r.width() * r.height())).sqrt());
        let (w, h) = ((r.width() * scale).round() as i32, (r.height() * scale).round() as i32);
        // Draw the whole page shifted so that only the region lands on the small bitmap.
        let config = PdfRenderConfig::new()
            .set_target_size((pw * scale).round() as i32, (ph * scale).round() as i32)
            .set_origin(-(r.x0 * scale).round() as i32, -(r.y0 * scale).round() as i32);
        let mut bitmap = PdfBitmap::empty(w.max(1), h.max(1), PdfBitmapFormat::BGRA).map_err(|e| e.to_string())?;
        page.render_into_bitmap_with_config(&mut bitmap, &config).map_err(|e| e.to_string())?;
        let path = self.out.join(format!("region-{index}-{}-{}-{w}x{h}.png", r.x0 as i32, r.y0 as i32));
        bitmap.as_image().map_err(|e| e.to_string())?.to_rgb8().save(&path).map_err(|e| e.to_string())?;
        Ok(path)
    }

    /// Converts PDF user space to display space (top-left origin, rotation applied).
    fn transform(page: &PdfPage) -> Result<impl Fn(f32, f32) -> (f32, f32), String> {
        const S: f32 = 20.0;
        let config = PdfRenderConfig::new().set_target_size((page.width().value * S) as i32, (page.height().value * S) as i32);
        let at = |x: f32, y: f32| -> Result<(f32, f32), String> {
            let (px, py) = page.points_to_pixels(PdfPoints::new(x), PdfPoints::new(y), &config).map_err(|e| e.to_string())?;
            Ok((px as f32 / S, py as f32 / S))
        };
        let o = at(0.0, 0.0)?;
        let x = at(1000.0, 0.0)?;
        let y = at(0.0, 1000.0)?;
        Ok(move |px: f32, py: f32| {
            (o.0 + px * (x.0 - o.0) / 1000.0 + py * (y.0 - o.0) / 1000.0, o.1 + px * (x.1 - o.1) / 1000.0 + py * (y.1 - o.1) / 1000.0)
        })
    }

    /// The page's characters, with any watermark text returned on its own.
    fn glyphs(page: &PdfPage) -> Result<(Vec<Glyph>, String), String> {
        let tf = Self::transform(page)?;
        let text = page.text().map_err(|e| e.to_string())?;
        let mut out = Vec::new();
        let mut high: Option<u32> = None;
        let mut sizes: Vec<f32> = text.chars().iter().filter(|c| !c.is_generated().unwrap_or(false)).map(|c| c.scaled_font_size().value).collect();
        sizes.sort_by(f32::total_cmp);
        let body_size = sizes.get(sizes.len() / 2).copied().unwrap_or(10.0).max(1.0);
        let mut removed = String::new();
        for c in text.chars().iter() {
            let mut code = c.unicode_value();
            // Characters outside the basic plane arrive as UTF-16 surrogate pairs.
            if (0xD800..0xDC00).contains(&code) {
                high = Some(code);
                continue;
            }
            if (0xDC00..0xE000).contains(&code) {
                if let Some(h) = high.take() {
                    code = 0x10000 + ((h - 0xD800) << 10) + (code - 0xDC00);
                }
            }
            let ch = match code {
                0x02 => '-', // PDFium's marker for a hyphen at a line break
                _ => char::from_u32(code).unwrap_or('\u{FFFD}'),
            };
            if c.is_generated().unwrap_or(false) && ch != '\n' && ch != '\r' && !ch.is_whitespace() {
                continue;
            }
            if !ch.is_whitespace() {
                let style = c.fill_color().ok().map(|k| Style {
                    angle: c.angle_degrees().unwrap_or(0.0),
                    size: c.scaled_font_size().value,
                    color: (k.red(), k.green(), k.blue(), k.alpha()),
                });
                if style.is_some_and(|s| watermark::is_watermark(s, body_size)) {
                    removed.push(ch);
                    continue;
                }
            } else {
                removed.push(' ');
            }
            let rect = match c.loose_bounds() {
                Ok(b) => {
                    let a = tf(b.left().value, b.bottom().value);
                    let d = tf(b.right().value, b.top().value);
                    Rect::new(a.0, a.1, d.0, d.1)
                }
                Err(_) if ch.is_whitespace() => Rect::default(),
                Err(_) => continue,
            };
            out.push(Glyph { ch, rect });
        }
        Ok((out, watermark::label(&removed)))
    }

    /// Straight path segments, used to find ruled tables.
    fn lines(page: &PdfPage) -> Result<Vec<Line>, String> {
        let tf = Self::transform(page)?;
        let mut lines = Vec::new();
        for object in page.objects().iter() {
            let Some(path) = object.as_path_object() else { continue };
            let Ok(matrix) = path.matrix() else { continue };
            let segments = path.segments().transform(matrix);
            let mut last: Option<(f32, f32)> = None;
            let mut start: Option<(f32, f32)> = None;
            for s in segments.iter() {
                let p = tf(s.x().value, s.y().value);
                match s.segment_type() {
                    PdfPathSegmentType::MoveTo => start = Some(p),
                    PdfPathSegmentType::LineTo => {
                        if let Some(a) = last {
                            lines.push(Line { x0: a.0, y0: a.1, x1: p.0, y1: p.1 });
                        }
                    }
                    _ => {}
                }
                if s.is_close() {
                    if let Some(a) = start {
                        lines.push(Line { x0: p.0, y0: p.1, x1: a.0, y1: a.1 });
                    }
                }
                last = Some(p);
                if lines.len() > 4000 {
                    return Ok(lines);
                }
            }
        }
        Ok(lines)
    }

    /// PDFium's view of the image objects on a page: (stored bytes, decoded pixels on demand).
    fn image_objects<'a>(object: PdfPageObject<'a>, depth: u32, out: &mut Vec<(Vec<u8>, Option<DynamicImage>)>, index: &images::Index) {
        if let Some(form) = object.as_x_object_form_object() {
            if depth < 12 {
                for child in form.iter() {
                    Self::image_objects(child, depth + 1, out, index);
                }
            }
            return;
        }
        let Some(img) = object.as_image_object() else { return };
        let Ok(raw) = img.get_raw_image_data() else {
            out.push((Vec::new(), None));
            return;
        };
        // Decoding is only needed for inline images and codecs not handled here.
        let needs_pixels = match index.find(&raw) {
            None => true,
            Some(_) => img.filters().iter().any(|f| matches!(f.name(), "JPXDecode" | "CCITTFaxDecode" | "JBIG2Decode")) || !matches!(img.color_space(), Ok(PdfColorSpace::DeviceRGB | PdfColorSpace::DeviceGray)),
        };
        let pixels = if needs_pixels { img.get_raw_image().ok() } else { None };
        out.push((raw, pixels));
    }

    /// Saves every image painted on a page.
    fn page_images(&self, page: &PdfPage, index: u32, items: &mut Vec<ImageItem>, failures: &mut Vec<Failure>) {
        let mut seen_by_pdfium = Vec::new();
        for object in page.objects().iter() {
            Self::image_objects(object, 0, &mut seen_by_pdfium, &self.index);
        }
        let mut add = |result: Result<ImageItem, String>, failures: &mut Vec<Failure>| match result {
            Ok(item) => {
                if !items.iter().any(|i| i.id == item.id) {
                    items.push(item);
                }
            }
            Err(e) => failures.push(Failure::new(Some(index), "image", e)),
        };
        let pixels_for = |raw: &[u8]| -> Result<DynamicImage, String> {
            seen_by_pdfium.iter().find(|(r, p)| r == raw && p.is_some()).and_then(|(_, p)| p.clone()).ok_or_else(|| "this image format could not be decoded".into())
        };

        // Exact image objects come from the page's content stream.
        let listed = self.objects.as_ref().and_then(|doc| {
            let page_id = *doc.get_pages().get(&(index + 1))?;
            match images::drawn_on_page(doc, page_id) {
                Ok(ids) => Some((doc, ids)),
                Err(e) => {
                    failures.push(Failure::new(Some(index), "image list", e));
                    None
                }
            }
        });
        let complete = listed.is_some();
        if let Some((doc, ids)) = listed {
            for id in ids {
                let raw = doc.get_object(id).and_then(|o| o.as_stream()).map(|s| s.content.clone()).unwrap_or_default();
                add(images::save(Some(doc), Some(id), &raw, || pixels_for(&raw), &self.out, Some(index)), failures);
            }
        }
        // What is left has no object of its own (inline images), or the list failed.
        for (raw, pixels) in &seen_by_pdfium {
            let id = self.index.find(raw);
            if complete && id.is_some() {
                continue;
            }
            let fallback = || pixels.clone().ok_or_else(|| "this image could not be decoded".to_string());
            add(images::save(self.objects.as_ref(), id, raw, fallback, &self.out, Some(index)), failures);
        }
    }

    /// Images stored in the file that no page draws (for example annotation artwork).
    pub fn orphan_images(&self, seen: &HashSet<String>) -> (Vec<ImageItem>, Vec<Failure>) {
        let (mut items, mut failures) = (Vec::new(), Vec::new());
        let Some(doc) = self.objects.as_ref() else { return (items, failures) };
        for id in self.index.orphans(doc, seen) {
            let Ok(s) = doc.get_object(id).and_then(|o| o.as_stream()) else { continue };
            let raw = s.content.clone();
            let no_fallback = || Err("this format cannot be decoded outside a page".to_string());
            match images::save(Some(doc), Some(id), &raw, no_fallback, &self.out, None) {
                Ok(item) => items.push(item),
                Err(e) => failures.push(Failure::new(None, format!("unplaced image (object {})", id.0), e)),
            }
        }
        (items, failures)
    }

    /// Detects damage that PDFium would silently paper over.
    fn integrity(&self, index: u32, failures: &mut Vec<Failure>) {
        let Some(doc) = self.objects.as_ref() else { return };
        let Some(&page_id) = doc.get_pages().get(&(index + 1)) else { return };
        for id in doc.get_page_contents(page_id) {
            let problem = match doc.get_object(id).and_then(|o| o.as_stream()) {
                Err(e) => Some(e.to_string()),
                Ok(s) if images::filter_names(doc, &s.dict) == ["FlateDecode"] => {
                    let mut z = flate2::read::ZlibDecoder::new(&s.content[..]);
                    std::io::copy(&mut std::io::Read::take(&mut z, 256 << 20), &mut std::io::sink()).err().map(|e| e.to_string())
                }
                Ok(_) => None,
            };
            if let Some(e) = problem {
                failures.push(Failure::new(Some(index), "page content is damaged; text or graphics may be missing", e));
            }
        }
    }

    /// Extracts text, images and tables of one page. Problems are recorded, not raised.
    pub fn extract(&self, index: u32, ocr: Option<&Ocr>, force_ocr: bool) -> PageData {
        let (width, height) = self.info.page_sizes.get(index as usize).copied().unwrap_or((612.0, 792.0));
        let mut data = PageData { index, width, height, ..Default::default() };
        if cfg!(debug_assertions) && std::env::var("PDFX_TEST_CRASH_PAGE").is_ok_and(|p| p == index.to_string()) {
            std::process::abort();
        }
        let page = match self.page(index) {
            Ok(p) => p,
            Err(e) => {
                data.failures.push(Failure::new(Some(index), "whole page", e));
                return data;
            }
        };
        self.integrity(index, &mut data.failures);

        let (glyphs, mark) = Self::glyphs(&page).unwrap_or_else(|e| {
            data.failures.push(Failure::new(Some(index), "text", e));
            Default::default()
        });
        data.watermark = mark;
        (data.text, data.words) = layout::reading_order(&glyphs);
        if !data.words.is_empty() {
            data.source = TextSource::Pdf;
        }

        let mut covered = 0.0f32;
        for object in page.objects().iter() {
            if object.as_image_object().is_some() || object.as_x_object_form_object().is_some() {
                if let Ok(b) = object.bounds() {
                    covered += (b.right().value - b.left().value).abs() * (b.top().value - b.bottom().value).abs();
                }
            }
        }
        self.page_images(&page, index, &mut data.images, &mut data.failures);
        let letters = data.text.chars().filter(|c| c.is_alphanumeric()).count();
        data.scanned = letters < 20 && covered > 0.5 * width * height;

        if force_ocr || data.scanned {
            match ocr {
                Some(engine) => match self.bitmap(&page, crate::ocr::DPI / 72.0).and_then(|img| self.recognize(engine, img.into_luma8(), index)) {
                    Ok((text, words)) => {
                        if !words.is_empty() {
                            data.text = text;
                            data.words = words;
                            data.source = TextSource::Ocr;
                        }
                    }
                    Err(e) => data.failures.push(Failure::new(Some(index), "OCR", e)),
                },
                None => data.failures.push(Failure::new(Some(index), "OCR", "OCR engine is not available")),
            }
        }

        match Self::lines(&page) {
            Ok(lines) => {
                // OCR words carry no glyph stream; rebuild one so tables work on scans too.
                let glyphs = if data.source == TextSource::Ocr { word_glyphs(&data.words) } else { glyphs };
                data.tables = tables::detect(&glyphs, &lines, &data.words, index);
            }
            Err(e) => data.failures.push(Failure::new(Some(index), "tables", e)),
        }
        data
    }

    /// OCR with watermarks whitened out. A page that looks tabular is read a second time
    /// with another layout setting, which finds the lone letters (grades) the first misses.
    fn recognize(&self, engine: &Ocr, mut image: image::GrayImage, page: u32) -> Result<(String, Vec<Word>), String> {
        watermark::whiten(&mut image);
        let (mut text, mut words) = engine.run(&image, &self.out, 3)?;
        if !tables::detect(&word_glyphs(&words), &[], &words, page).is_empty() {
            let (_, second) = engine.run(&image, &self.out, 4)?;
            if watermark::add_missing(&mut words, second) > 0 {
                (text, words) = layout::reading_order(&word_glyphs(&words));
            }
        }
        Ok((text, words))
    }

    /// Table inside a box drawn by the user.
    pub fn table_in(&self, index: u32, region: Rect, known: &[Word]) -> Result<Table, String> {
        let page = self.page(index)?;
        let mut glyphs = Self::glyphs(&page)?.0;
        let mut words = layout::reading_order(&glyphs).1;
        if words.is_empty() {
            words = known.to_vec();
            glyphs = word_glyphs(&words);
        }
        tables::in_region(&glyphs, &Self::lines(&page)?, &words, index, region).ok_or_else(|| "no text in the selected region".into())
    }

    /// Metadata, bookmarks, links, annotations, forms, attachments, fonts, signatures.
    pub fn doc_objects(&self) -> DocObjects {
        match &self.objects {
            Some(doc) => crate::objects::collect(doc, &self.doc, self.file_len, &self.out),
            None => {
                let mut o = DocObjects::default();
                o.failures.push(Failure::new(None, "document objects", "the file structure is too damaged to read them"));
                o
            }
        }
    }
}

/// Spreads each word's box over its characters.
fn word_glyphs(words: &[Word]) -> Vec<Glyph> {
    words
        .iter()
        .flat_map(|w| {
            let n = w.text.chars().count().max(1) as f32;
            let step = w.rect.width() / n;
            w.text
                .chars()
                .enumerate()
                .map(move |(i, ch)| {
                    let x = w.rect.x0 + i as f32 * step;
                    Glyph { ch, rect: Rect::new(x, w.rect.y0, x + step, w.rect.y1) }
                })
                .chain(std::iter::once(Glyph { ch: ' ', rect: Rect::default() }))
        })
        .collect()
}
