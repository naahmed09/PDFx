//! Embedded image extraction. PDFium finds the images on a page; lopdf supplies the
//! original stream and dictionary (soft mask, color space) for each one.
use crate::model::ImageItem;
use image::{DynamicImage, GrayImage, RgbImage, RgbaImage};
use lopdf::{Dictionary, Document, Object, ObjectId, Stream};
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};
use std::io::Read;
use std::path::Path;

const MAX_PIXELS: u64 = 120_000_000;
const MAX_STREAM: u64 = 512 * 1024 * 1024;

pub fn hash(data: &[u8]) -> [u8; 32] {
    Sha256::digest(data).into()
}

fn hex(h: &[u8]) -> String {
    h.iter().take(8).map(|b| format!("{b:02x}")).collect()
}

/// Maps the hash of each image stream's stored bytes to its object.
#[derive(Default)]
pub struct Index {
    by_hash: HashMap<[u8; 32], ObjectId>,
    /// Image objects used only as masks of other images.
    masks: HashSet<ObjectId>,
}

impl Index {
    pub fn build(doc: &Document) -> Index {
        let mut idx = Index::default();
        for (id, obj) in &doc.objects {
            let Object::Stream(s) = obj else { continue };
            if !matches!(s.dict.get(b"Subtype"), Ok(Object::Name(n)) if n == b"Image") {
                continue;
            }
            idx.by_hash.insert(hash(&s.content), *id);
            for key in [b"SMask".as_slice(), b"Mask".as_slice()] {
                if let Ok(Object::Reference(r)) = s.dict.get(key) {
                    idx.masks.insert(*r);
                }
            }
        }
        idx
    }

    pub fn find(&self, data: &[u8]) -> Option<ObjectId> {
        self.by_hash.get(&hash(data)).copied()
    }

    /// Images present in the file that were never seen on a page.
    pub fn orphans(&self, doc: &Document, seen: &HashSet<String>) -> Vec<ObjectId> {
        let mut v: Vec<ObjectId> = self
            .by_hash
            .values()
            .filter(|id| !self.masks.contains(id) && !seen.contains(&identity(doc, **id)))
            .copied()
            .collect();
        v.sort();
        v
    }
}

/// Identifies an image by its pixels and its mask: many files reuse one color layer
/// with different transparency.
pub fn identity(doc: &Document, id: ObjectId) -> String {
    let Ok(s) = doc.get_object(id).and_then(|o| o.as_stream()) else { return String::new() };
    let mut h = Sha256::new();
    h.update(&s.content);
    for key in [b"SMask".as_slice(), b"Mask".as_slice()] {
        if let Some(Object::Stream(m)) = get(doc, &s.dict, key) {
            h.update(&m.content);
        }
    }
    if let Ok(c) = s.dict.get(b"ColorSpace") {
        h.update(format!("{c:?}"));
    }
    hex(&h.finalize())
}

/// Image objects actually painted by a page, in drawing order, including those inside
/// form XObjects.
pub fn drawn_on_page(doc: &Document, page: ObjectId) -> Result<Vec<ObjectId>, String> {
    let mut resources = None;
    let mut node = doc.get_dictionary(page).map_err(|e| e.to_string())?;
    for _ in 0..32 {
        if let Some(Object::Dictionary(r)) = get(doc, node, b"Resources") {
            resources = Some(r);
            break;
        }
        match get(doc, node, b"Parent") {
            Some(Object::Dictionary(p)) => node = p,
            _ => break,
        }
    }
    let content = doc.get_page_content(page);
    let mut out = Vec::new();
    if let Some(r) = resources {
        walk(doc, &content, r, 0, &mut HashSet::new(), &mut out)?;
    }
    Ok(out)
}

fn walk(
    doc: &Document,
    content: &[u8],
    resources: &Dictionary,
    depth: u32,
    visited: &mut HashSet<ObjectId>,
    out: &mut Vec<ObjectId>,
) -> Result<(), String> {
    let Some(Object::Dictionary(xobjects)) = get(doc, resources, b"XObject") else { return Ok(()) };
    let operations = lopdf::content::Content::decode(content).map_err(|e| e.to_string())?.operations;
    for op in operations.iter().filter(|o| o.operator == "Do") {
        let Some(Ok(name)) = op.operands.first().map(|o| o.as_name()) else { continue };
        let Ok(Object::Reference(id)) = xobjects.get(name) else { continue };
        let Ok(s) = doc.get_object(*id).and_then(|o| o.as_stream()) else { return Err(format!("drawing object {} is missing", id.0)) };
        match s.dict.get(b"Subtype").ok().and_then(|o| o.as_name().ok()) {
            Some(b"Image") => {
                if !out.contains(id) {
                    out.push(*id);
                }
            }
            Some(b"Form") if depth < 12 && visited.insert(*id) => {
                let own = match get(doc, &s.dict, b"Resources") {
                    Some(Object::Dictionary(r)) => r,
                    _ => resources,
                };
                walk(doc, &decoded(doc, s)?, own, depth + 1, visited, out)?;
            }
            _ => {}
        }
    }
    Ok(())
}

fn resolve<'a>(doc: &'a Document, o: &'a Object) -> &'a Object {
    doc.dereference(o).map(|(_, o)| o).unwrap_or(o)
}

fn get<'a>(doc: &'a Document, d: &'a Dictionary, key: &[u8]) -> Option<&'a Object> {
    d.get(key).ok().map(|o| resolve(doc, o))
}

fn int(doc: &Document, d: &Dictionary, key: &[u8]) -> Option<i64> {
    get(doc, d, key).and_then(|o| o.as_i64().ok())
}

pub fn filter_names(doc: &Document, d: &Dictionary) -> Vec<String> {
    let name = |o: &Object| resolve(doc, o).as_name().ok().map(|n| String::from_utf8_lossy(n).into_owned());
    match get(doc, d, b"Filter") {
        Some(Object::Array(a)) => a.iter().filter_map(name).collect(),
        Some(o) => name(o).into_iter().collect(),
        None => Vec::new(),
    }
}

/// Undoes every general-purpose filter, refusing to expand without limit.
fn decoded(doc: &Document, s: &Stream) -> Result<Vec<u8>, String> {
    let filters = filter_names(doc, &s.dict);
    if filters.is_empty() {
        return Ok(s.content.clone());
    }
    if filters == ["FlateDecode"] {
        let mut probe = flate2::read::ZlibDecoder::new(&s.content[..]).take(MAX_STREAM);
        std::io::copy(&mut probe, &mut std::io::sink()).map_err(|e| format!("damaged compressed data: {e}"))?;
    }
    s.decompressed_content_with_limit(MAX_STREAM as usize).map_err(|e| e.to_string())
}

/// For JPEG and JPEG 2000 images, the image file itself with any transport filters removed.
fn codec_payload(doc: &Document, s: &Stream) -> Option<(&'static str, Vec<u8>)> {
    let filters = filter_names(doc, &s.dict);
    let (last, before) = filters.split_last()?;
    let ext = match last.as_str() {
        "DCTDecode" => "jpg",
        "JPXDecode" => "jp2",
        _ => return None,
    };
    if before.is_empty() {
        return Some((ext, s.content.clone()));
    }
    let mut outer = s.clone();
    let names = before.iter().map(|f| Object::Name(f.clone().into_bytes())).collect();
    outer.dict.set("Filter", Object::Array(names));
    outer.dict.remove(b"DecodeParms");
    outer.decompressed_content_with_limit(MAX_STREAM as usize).ok().map(|d| (ext, d))
}

#[derive(Clone, Copy, PartialEq)]
enum Base {
    Gray,
    Rgb,
    Cmyk,
}

enum Space {
    Plain(Base),
    Indexed(Base, Vec<u8>),
}

fn channels(b: Base) -> usize {
    match b {
        Base::Gray => 1,
        Base::Rgb => 3,
        Base::Cmyk => 4,
    }
}

fn color_space(doc: &Document, o: &Object) -> Option<Space> {
    match resolve(doc, o) {
        Object::Name(n) => match n.as_slice() {
            b"DeviceGray" | b"CalGray" | b"G" => Some(Space::Plain(Base::Gray)),
            b"DeviceRGB" | b"CalRGB" | b"RGB" => Some(Space::Plain(Base::Rgb)),
            b"DeviceCMYK" | b"CMYK" => Some(Space::Plain(Base::Cmyk)),
            _ => None,
        },
        Object::Array(a) => match resolve(doc, a.first()?).as_name().ok()? {
            b"ICCBased" => {
                let s = resolve(doc, a.get(1)?).as_stream().ok()?;
                match int(doc, &s.dict, b"N")? {
                    1 => Some(Space::Plain(Base::Gray)),
                    3 => Some(Space::Plain(Base::Rgb)),
                    4 => Some(Space::Plain(Base::Cmyk)),
                    _ => None,
                }
            }
            b"CalGray" => Some(Space::Plain(Base::Gray)),
            b"CalRGB" => Some(Space::Plain(Base::Rgb)),
            b"Indexed" | b"I" => {
                let Space::Plain(base) = color_space(doc, a.get(1)?)? else { return None };
                let table = match resolve(doc, a.get(3)?) {
                    Object::String(b, _) => b.clone(),
                    Object::Stream(s) => decoded(doc, s).ok()?,
                    _ => return None,
                };
                Some(Space::Indexed(base, table))
            }
            _ => None,
        },
        _ => None,
    }
}

/// Expands packed samples of 1, 2, 4, 8 or 16 bits to one byte each.
fn unpack(data: &[u8], w: usize, h: usize, n: usize, bpc: usize, scale: bool) -> Result<Vec<u8>, String> {
    let row_bytes = (w * n * bpc).div_ceil(8);
    if data.len() < row_bytes * h {
        return Err("image data is shorter than its dimensions".into());
    }
    let mut out = Vec::with_capacity(w * h * n);
    for row in data.chunks(row_bytes).take(h) {
        for i in 0..w * n {
            let v = match bpc {
                8 => row[i],
                16 => row[i * 2],
                1 | 2 | 4 => {
                    let bit = i * bpc;
                    let v = (row[bit / 8] >> (8 - bpc - bit % 8)) & ((1 << bpc) - 1);
                    if scale {
                        v * (255 / ((1u8 << bpc) - 1))
                    } else {
                        v
                    }
                }
                _ => return Err(format!("unsupported bit depth {bpc}")),
            };
            out.push(v);
        }
    }
    Ok(out)
}

fn to_image(samples: Vec<u8>, base: Base, w: u32, h: u32) -> Option<DynamicImage> {
    match base {
        Base::Gray => GrayImage::from_raw(w, h, samples).map(DynamicImage::ImageLuma8),
        Base::Rgb => RgbImage::from_raw(w, h, samples).map(DynamicImage::ImageRgb8),
        Base::Cmyk => {
            let rgb = samples
                .chunks_exact(4)
                .flat_map(|p| {
                    let k = 255 - p[3] as u32;
                    [0, 1, 2].map(|i| ((255 - p[i] as u32) * k / 255) as u8)
                })
                .collect();
            RgbImage::from_raw(w, h, rgb).map(DynamicImage::ImageRgb8)
        }
    }
}

fn dimensions(doc: &Document, d: &Dictionary) -> Result<(u32, u32), String> {
    let w = int(doc, d, b"Width").unwrap_or(0);
    let h = int(doc, d, b"Height").unwrap_or(0);
    if w <= 0 || h <= 0 || (w as u64).saturating_mul(h as u64) > MAX_PIXELS {
        return Err(format!("unsupported image size {w}x{h}"));
    }
    Ok((w as u32, h as u32))
}

fn inverted(doc: &Document, d: &Dictionary) -> bool {
    matches!(get(doc, d, b"Decode"), Some(Object::Array(a))
        if a.len() >= 2 && a[0].as_float().unwrap_or(0.0) > a[1].as_float().unwrap_or(1.0))
}

/// Decodes pixels of an image XObject without its masks.
fn pixels(doc: &Document, s: &Stream) -> Result<DynamicImage, String> {
    let (w, h) = dimensions(doc, &s.dict)?;
    let filters = filter_names(doc, &s.dict);
    if let Some(("jpg", data)) = codec_payload(doc, s) {
        return image::load_from_memory_with_format(&data, image::ImageFormat::Jpeg).map_err(|e| e.to_string());
    }
    if filters.iter().any(|f| matches!(f.as_str(), "DCTDecode" | "JPXDecode" | "CCITTFaxDecode" | "JBIG2Decode")) {
        return Err("needs the PDF renderer".into());
    }
    let data = decoded(doc, s)?;
    let stencil = matches!(get(doc, &s.dict, b"ImageMask"), Some(Object::Boolean(true)));
    let bpc = if stencil { 1 } else { int(doc, &s.dict, b"BitsPerComponent").unwrap_or(8) as usize };
    let space = if stencil {
        Space::Plain(Base::Gray)
    } else {
        s.dict.get(b"ColorSpace").ok().and_then(|c| color_space(doc, c)).ok_or("unsupported color space")?
    };
    let (n, scale) = match &space {
        Space::Plain(b) => (channels(*b), true),
        Space::Indexed(..) => (1, false),
    };
    let mut samples = unpack(&data, w as usize, h as usize, n, bpc, scale)?;
    let img = match space {
        Space::Plain(base) => {
            if inverted(doc, &s.dict) {
                samples.iter_mut().for_each(|v| *v = 255 - *v);
            }
            to_image(samples, base, w, h)
        }
        Space::Indexed(base, table) => {
            let n = channels(base);
            let mut out = Vec::with_capacity(samples.len() * n);
            for i in samples {
                let at = i as usize * n;
                out.extend_from_slice(table.get(at..at + n).ok_or("palette index out of range")?);
            }
            to_image(out, base, w, h)
        }
    };
    img.ok_or_else(|| "image data does not match its dimensions".into())
}

/// Alpha channel from a soft mask, stencil mask or color key, if the image has one.
fn alpha(doc: &Document, s: &Stream, color: &DynamicImage) -> Result<Option<GrayImage>, String> {
    let (w, h) = (color.width(), color.height());
    let fit = |m: GrayImage| {
        if m.dimensions() == (w, h) {
            m
        } else {
            image::imageops::resize(&m, w, h, image::imageops::FilterType::Triangle)
        }
    };
    if let Some(Object::Stream(m)) = get(doc, &s.dict, b"SMask") {
        return Ok(Some(fit(pixels(doc, m)?.into_luma8())));
    }
    match get(doc, &s.dict, b"Mask") {
        Some(Object::Stream(m)) => {
            // Stencil: a sample of 1 (after Decode) hides the pixel.
            let mut a = pixels(doc, m)?.into_luma8();
            a.pixels_mut().for_each(|p| p.0[0] = 255 - p.0[0]);
            Ok(Some(fit(a)))
        }
        Some(Object::Array(key)) => {
            let rgb = color.to_rgb8();
            let k: Vec<u8> = key.iter().filter_map(|o| o.as_i64().ok()).map(|v| v.clamp(0, 255) as u8).collect();
            Ok(Some(GrayImage::from_fn(w, h, |x, y| {
                let p = rgb.get_pixel(x, y).0;
                let hidden = k.len() >= 2 && k.chunks(2).enumerate().all(|(i, r)| r.len() == 2 && p[i.min(2)] >= r[0] && p[i.min(2)] <= r[1]);
                image::Luma([if hidden { 0 } else { 255 }])
            })))
        }
        _ => Ok(None),
    }
}

fn with_alpha(color: DynamicImage, a: &GrayImage) -> DynamicImage {
    let rgb = color.into_rgb8();
    DynamicImage::ImageRgba8(RgbaImage::from_fn(rgb.width(), rgb.height(), |x, y| {
        let p = rgb.get_pixel(x, y).0;
        image::Rgba([p[0], p[1], p[2], a.get_pixel(x, y).0[0]])
    }))
}

fn write(dir: &Path, name: &str, data: &[u8]) -> Result<String, String> {
    let path = dir.join(name);
    std::fs::write(&path, data).map_err(|e| e.to_string())?;
    Ok(path.to_string_lossy().into_owned())
}

fn write_png(dir: &Path, name: &str, img: &DynamicImage) -> Result<String, String> {
    let path = dir.join(name);
    img.save_with_format(&path, image::ImageFormat::Png).map_err(|e| e.to_string())?;
    Ok(path.to_string_lossy().into_owned())
}

/// Saves one image. `fallback` is PDFium's decode of the same image, used for codecs
/// that are not decoded here (JPX, CCITT, JBIG2, special color spaces).
pub fn save(
    doc: Option<&Document>,
    id: Option<ObjectId>,
    raw: &[u8],
    fallback: impl FnOnce() -> Result<DynamicImage, String>,
    dir: &Path,
    page: Option<u32>,
) -> Result<ImageItem, String> {
    let digest = match doc.zip(id) {
        Some((d, i)) => identity(d, i),
        None => hex(&hash(raw)),
    };
    let found = doc.zip(id).and_then(|(d, id)| d.get_object(id).ok().and_then(|o| o.as_stream().ok()).map(|s| (d, s)));
    let item = |file: String, ext: &str, preview: String, w: u32, h: u32, alpha: bool, note: &str| ImageItem {
        id: digest.clone(),
        page,
        file,
        ext: ext.into(),
        preview,
        width: w,
        height: h,
        alpha,
        note: note.into(),
    };

    let Some((doc, s)) = found else {
        // Inline images have no object of their own.
        let img = fallback()?;
        let file = write_png(dir, &format!("{digest}.png"), &img)?;
        return Ok(item(file.clone(), "png", file, img.width(), img.height(), img.color().has_alpha(), "inline image"));
    };

    let masked = s.dict.has(b"SMask") || s.dict.has(b"Mask");
    let cmyk = matches!(s.dict.get(b"ColorSpace").ok().and_then(|c| color_space(doc, c)), Some(Space::Plain(Base::Cmyk)));

    // Keep the original encoding when it is a complete image file on its own.
    if let Some((ext, data)) = codec_payload(doc, s).filter(|_| !masked) {
        let (w, h) = dimensions(doc, &s.dict)?;
        let file = write(dir, &format!("{digest}.{ext}"), &data)?;
        let preview = if ext == "jpg" && !cmyk {
            file.clone()
        } else {
            let img = if ext == "jpg" { pixels(doc, s) } else { fallback() }?;
            write_png(dir, &format!("{digest}.preview.png"), &img)?
        };
        return Ok(item(file, ext, preview, w, h, false, "original encoding"));
    }

    let (color, note) = match pixels(doc, s) {
        Ok(img) => (img, if cmyk { "converted from CMYK" } else { "" }),
        Err(reason) => (fallback().map_err(|e| format!("{reason}; {e}"))?, "decoded by PDFium"),
    };
    let mask = alpha(doc, s, &color).map_err(|e| format!("transparency mask: {e}"))?;
    let img = match &mask {
        Some(a) => with_alpha(color, a),
        None => color,
    };
    let file = write_png(dir, &format!("{digest}.png"), &img)?;
    Ok(item(file.clone(), "png", file, img.width(), img.height(), mask.is_some(), note))
}
