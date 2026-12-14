//! Locates the components shipped inside the installed application.
use pdfx_core::worker::Resources;
use std::path::PathBuf;

pub fn find() -> Result<Resources, String> {
    // Overrides exist for development only: a release build loads nothing but its own files.
    if cfg!(debug_assertions) {
        if let Some(r) = Resources::from_env() {
            return Ok(r);
        }
    }
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let dir = exe.parent().ok_or("no application folder")?.to_path_buf();
    let first = |candidates: [PathBuf; 2], file: &str| candidates.iter().find(|d| d.join(file).is_file()).cloned().unwrap_or_else(|| candidates[0].clone());

    let library = if cfg!(windows) {
        "pdfium.dll"
    } else if cfg!(target_os = "macos") {
        "libpdfium.dylib"
    } else {
        "libpdfium.so"
    };
    Ok(Resources {
        pdfium_dir: first([dir.clone(), dir.join("../Frameworks")], library),
        tesseract: dir.join(if cfg!(windows) { "tesseract.exe" } else { "tesseract" }),
        tessdata: first([dir.join("tessdata"), dir.join("../Resources/tessdata")], "eng.traineddata"),
    })
}
