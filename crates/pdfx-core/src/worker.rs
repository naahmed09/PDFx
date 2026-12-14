//! The PDF worker runs PDFium in a child process, so that a native crash or hang on a
//! hostile page cannot take the app down. Protocol: one JSON object per line.
use crate::model::*;
use crate::ocr::Ocr;
use crate::pdf::{self, Session};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::io::{BufRead, Write};
use std::path::PathBuf;

/// Marks protocol lines so stray library output on stdout is ignored.
pub const MARK: &str = "\u{1}PDFX ";

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum Request {
    Open { path: PathBuf, password: Option<String>, out: PathBuf },
    Render { page: u32, width: u32 },
    Region { page: u32, rect: Rect, dpi: f32 },
    Page { page: u32, ocr: bool, force_ocr: bool },
    TableIn { page: u32, rect: Rect, words: Vec<Word> },
    Objects,
    Orphans { seen: Vec<String> },
}

/// Where the worker finds its bundled components.
#[derive(Clone, Debug)]
pub struct Resources {
    pub pdfium_dir: PathBuf,
    pub tesseract: PathBuf,
    pub tessdata: PathBuf,
}

impl Resources {
    pub fn to_env(&self) -> [(&'static str, &PathBuf); 3] {
        [("PDFX_PDFIUM_DIR", &self.pdfium_dir), ("PDFX_TESSERACT", &self.tesseract), ("PDFX_TESSDATA", &self.tessdata)]
    }
    pub fn from_env() -> Option<Resources> {
        let var = |k| std::env::var_os(k).map(PathBuf::from);
        Some(Resources { pdfium_dir: var("PDFX_PDFIUM_DIR")?, tesseract: var("PDFX_TESSERACT")?, tessdata: var("PDFX_TESSDATA")? })
    }
}

fn handle(session: &mut Option<Session>, resources: &Resources, pdfium: &'static pdfium_render::prelude::Pdfium, req: Request) -> Result<Value, String> {
    let to = |v: serde_json::Result<Value>| v.map_err(|e| e.to_string());
    if let Request::Open { path, password, out } = req {
        let s = Session::open(pdfium, &path, password.as_deref(), &out)?;
        let info = to(serde_json::to_value(&s.info));
        *session = Some(s);
        return info;
    }
    let s = session.as_ref().ok_or("no document is open")?;
    match req {
        Request::Open { .. } => unreachable!("handled above"),
        Request::Render { page, width } => Ok(json!(s.render(page, width)?)),
        Request::Region { page, rect, dpi } => Ok(json!(s.region(page, rect, dpi)?)),
        Request::Page { page, ocr, force_ocr } => {
            let engine = Ocr { program: resources.tesseract.clone(), tessdata: resources.tessdata.clone() };
            to(serde_json::to_value(s.extract(page, ocr.then_some(&engine), force_ocr)))
        }
        Request::TableIn { page, rect, words } => to(serde_json::to_value(s.table_in(page, rect, &words)?)),
        Request::Objects => to(serde_json::to_value(s.doc_objects())),
        Request::Orphans { seen } => to(serde_json::to_value(s.orphan_images(&seen.into_iter().collect()))),
    }
}

/// Entry point of the child process. Returns when stdin closes.
pub fn serve() {
    let Some(resources) = Resources::from_env() else {
        eprintln!("worker: resource paths are not set");
        std::process::exit(2);
    };
    let pdfium = pdf::bind_pdfium(&resources.pdfium_dir);
    let mut session = None;
    let stdin = std::io::stdin();
    for line in stdin.lock().lines() {
        let Ok(line) = line else { break };
        let reply = match (&pdfium, serde_json::from_str::<Request>(&line)) {
            (Err(e), _) => json!({ "err": e }),
            (_, Err(e)) => json!({ "err": e.to_string() }),
            (Ok(p), Ok(req)) => {
                let run = std::panic::AssertUnwindSafe(|| handle(&mut session, &resources, p, req));
                match std::panic::catch_unwind(run) {
                    Ok(Ok(v)) => json!({ "ok": v }),
                    Ok(Err(e)) => json!({ "err": e }),
                    Err(_) => json!({ "err": "internal error while processing this request" }),
                }
            }
        };
        let mut out = std::io::stdout().lock();
        if writeln!(out, "{MARK}{reply}").and_then(|_| out.flush()).is_err() {
            break;
        }
    }
}
