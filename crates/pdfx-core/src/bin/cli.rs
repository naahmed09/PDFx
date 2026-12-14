//! Command line front end: the worker process for tests, and headless extraction.
//!   pdfx-cli --worker
//!   pdfx-cli extract FILE.pdf OUT.zip [--password P] [--no-ocr]
use pdfx_core::engine::{Engine, Launcher};
use pdfx_core::worker::{self, Resources};
use std::path::PathBuf;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().is_some_and(|a| a == "--worker") {
        return worker::serve();
    }
    if args.len() < 3 || args[0] != "extract" {
        eprintln!("usage: pdfx-cli extract FILE.pdf OUT.zip [--password P] [--no-ocr]");
        std::process::exit(2);
    }
    let run = || -> Result<(), String> {
        let resources = Resources::from_env().ok_or("set PDFX_PDFIUM_DIR, PDFX_TESSERACT and PDFX_TESSDATA")?;
        let program: PathBuf = std::env::current_exe().map_err(|e| e.to_string())?;
        let engine = Engine::new(Launcher { program, args: vec!["--worker".into()], resources });
        let password = args.iter().position(|a| a == "--password").and_then(|i| args.get(i + 1).cloned());
        engine.open(args[1].as_ref(), password)?;
        let ocr = !args.iter().any(|a| a == "--no-ocr");
        engine.extract_all(ocr, &|done, total| eprintln!("page {done}/{total}"))?;
        let report = pdfx_core::export::export(&engine.snapshot()?, &[], "zip", args[2].as_ref())?;
        for f in &report.failures {
            eprintln!("problem: page {:?}: {}: {}", f.page.map(|p| p + 1), f.what, f.error);
        }
        engine.shutdown();
        Ok(())
    };
    if let Err(e) = run() {
        eprintln!("error: {e}");
        std::process::exit(1);
    }
}
