//! Runs each feature check in its own test. The same checks run inside the installed app
//! (`--selftest`). Set PDFX_PDFIUM_DIR, PDFX_TESSERACT and PDFX_TESSDATA first
//! (see scripts/env.sh).
use pdfx_core::engine::Launcher;
use pdfx_core::selftest::{self, Env};
use pdfx_core::worker::Resources;
use std::path::PathBuf;

fn env(name: &str) -> Env {
    let resources = Resources::from_env().expect("run `source scripts/env.sh` first");
    Env {
        launcher: Launcher { program: env!("CARGO_BIN_EXE_pdfx-cli").into(), args: vec!["--worker".into()], resources },
        fixtures: PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures"),
        out: PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(name),
    }
}

macro_rules! checks {
    ($($name:ident),+) => {$(
        #[test]
        fn $name() {
            if let Err(e) = selftest::$name(&env(stringify!($name))) {
                panic!("{e}");
            }
        }
    )+};
}

checks!(multicolumn, document_objects, search, scanned_pages_use_ocr, watermarks_are_left_out, tables_are_detected_edited_and_exported, vector_region_renders_to_png, images_keep_format_resolution_and_transparency, clipboard_payloads, forms_are_read, rotated_pages, attachments_are_sanitized_and_signatures_listed, encrypted_files_need_the_password, copy_restrictions_are_respected, damaged_files_never_crash, every_export_format, large_documents_report_progress_and_cancel);
