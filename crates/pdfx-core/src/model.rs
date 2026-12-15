//! Data types shared by the worker, the app and the exporters.
//! Page coordinates are PDF points, origin at the top left of the page as displayed.
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct Rect {
    pub x0: f32,
    pub y0: f32,
    pub x1: f32,
    pub y1: f32,
}

impl Rect {
    pub fn new(x0: f32, y0: f32, x1: f32, y1: f32) -> Self {
        Rect { x0: x0.min(x1), y0: y0.min(y1), x1: x0.max(x1), y1: y0.max(y1) }
    }
    pub fn width(&self) -> f32 {
        self.x1 - self.x0
    }
    pub fn height(&self) -> f32 {
        self.y1 - self.y0
    }
    pub fn cx(&self) -> f32 {
        (self.x0 + self.x1) / 2.0
    }
    pub fn cy(&self) -> f32 {
        (self.y0 + self.y1) / 2.0
    }
    pub fn union(&self, o: &Rect) -> Rect {
        Rect { x0: self.x0.min(o.x0), y0: self.y0.min(o.y0), x1: self.x1.max(o.x1), y1: self.y1.max(o.y1) }
    }
    pub fn contains(&self, x: f32, y: f32) -> bool {
        x >= self.x0 && x <= self.x1 && y >= self.y0 && y <= self.y1
    }
}

/// Something that could not be extracted. Always shown to the user and written to manifests.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Failure {
    pub page: Option<u32>,
    pub what: String,
    pub error: String,
}

impl Failure {
    pub fn new(page: Option<u32>, what: impl Into<String>, error: impl ToString) -> Self {
        Failure { page, what: what.into(), error: error.to_string() }
    }
}

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum TextSource {
    #[default]
    None,
    Pdf,
    Ocr,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Word {
    pub text: String,
    pub rect: Rect,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ImageItem {
    /// Content hash prefix. Identical images share an id.
    pub id: String,
    pub page: Option<u32>,
    /// File holding the image in its best available format.
    pub file: String,
    pub ext: String,
    /// A PNG or JPEG usable for preview and clipboard (may equal `file`).
    pub preview: String,
    pub width: u32,
    pub height: u32,
    pub alpha: bool,
    pub note: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Table {
    pub page: u32,
    pub rect: Rect,
    /// "ruled", "aligned", "region" or "edited"
    pub method: String,
    pub rows: Vec<Vec<String>>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct PageData {
    pub index: u32,
    pub width: f32,
    pub height: f32,
    pub text: String,
    /// Words in reading order, used for the selectable overlay.
    pub words: Vec<Word>,
    pub source: TextSource,
    /// Watermark text that was left out of `text` and the tables.
    #[serde(default)]
    pub watermark: String,
    /// The page looks like a scan.
    pub scanned: bool,
    pub images: Vec<ImageItem>,
    pub tables: Vec<Table>,
    pub failures: Vec<Failure>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Permissions {
    pub encrypted: bool,
    pub can_extract: bool,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct DocInfo {
    pub file_name: String,
    pub page_count: u32,
    /// (width, height) in points for every page.
    pub page_sizes: Vec<(f32, f32)>,
    pub permissions: Permissions,
    pub failures: Vec<Failure>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Bookmark {
    pub level: u32,
    pub title: String,
    pub page: Option<u32>,
    pub url: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Link {
    pub page: u32,
    pub rect: Rect,
    pub url: Option<String>,
    pub target_page: Option<u32>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Annotation {
    pub page: u32,
    pub kind: String,
    pub author: String,
    pub contents: String,
    pub modified: String,
    pub is_reply: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct FormField {
    pub name: String,
    pub kind: String,
    pub value: String,
    pub options: Vec<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Attachment {
    /// Sanitized, unique file name.
    pub name: String,
    pub original_name: String,
    pub description: String,
    pub size: u64,
    pub file: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Font {
    pub name: String,
    pub kind: String,
    pub embedded: bool,
    pub subset: bool,
    pub encoding: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Signature {
    pub field: String,
    pub signer: String,
    pub date: String,
    pub reason: String,
    pub location: String,
    pub contact: String,
    pub format: String,
    pub covers_whole_file: bool,
    pub status: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct DocObjects {
    pub metadata: Vec<(String, String)>,
    pub xmp: String,
    pub bookmarks: Vec<Bookmark>,
    pub links: Vec<Link>,
    pub annotations: Vec<Annotation>,
    pub forms: Vec<FormField>,
    pub attachments: Vec<Attachment>,
    pub fonts: Vec<Font>,
    pub signatures: Vec<Signature>,
    pub failures: Vec<Failure>,
}
