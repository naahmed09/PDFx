//! The bridge between the window and the core. The window never supplies a file path:
//! paths come from native dialogs, drag and drop, or the operating system.
use crate::resources;
use arboard::{Clipboard, ImageData};
use pdfx_core::engine::{clean_stale_temp, Engine, Hit, Launcher, Summary};
use pdfx_core::export::{self, Clip, ItemRef, Report};
use pdfx_core::model::*;
use serde::Serialize;
use std::borrow::Cow;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use tauri::ipc::Response;
use tauri::{AppHandle, DragDropEvent, Emitter, Manager, State, WebviewWindowBuilder, WindowEvent};
use tauri_plugin_dialog::DialogExt;

struct App {
    engine: Arc<Engine>,
    /// File chosen but not yet opened (it may be waiting for a password).
    pending: Mutex<Option<PathBuf>>,
    clipboard: Mutex<Option<Clipboard>>,
}

type Cmd<T> = Result<T, String>;

/// Runs blocking work off the interface thread.
async fn blocking<T: Send + 'static>(f: impl FnOnce() -> Cmd<T> + Send + 'static) -> Cmd<T> {
    tauri::async_runtime::spawn_blocking(f).await.map_err(|e| e.to_string())?
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

/// Development builds can skip the native save dialog so that UI tests can export.
fn test_save_dir() -> Option<PathBuf> {
    if cfg!(debug_assertions) {
        std::env::var_os("PDFX_TEST_SAVE_DIR").map(PathBuf::from)
    } else {
        None
    }
}

fn save_path(app: &AppHandle, name: &str, ext: &str) -> Option<PathBuf> {
    if let Some(d) = test_save_dir() {
        return Some(d.join(name));
    }
    app.dialog().file().set_file_name(name).add_filter(ext.to_uppercase(), &[ext]).blocking_save_file()?.into_path().ok()
}

fn folder_path(app: &AppHandle) -> Option<PathBuf> {
    if let Some(d) = test_save_dir() {
        return Some(d.join("folder"));
    }
    app.dialog().file().blocking_pick_folder()?.into_path().ok()
}

#[tauri::command]
async fn choose_file(app: AppHandle) -> Cmd<bool> {
    blocking(move || {
        let picked = app.dialog().file().add_filter("PDF", &["pdf"]).blocking_pick_file().and_then(|f| f.into_path().ok());
        let chosen = picked.is_some();
        if chosen {
            *lock(&app.state::<App>().pending) = picked;
        }
        Ok(chosen)
    })
    .await
}

/// Opens the pending file. Returns `None` when no file is waiting.
#[tauri::command]
async fn open_document(state: State<'_, App>, password: Option<String>) -> Cmd<Option<DocInfo>> {
    let Some(path) = lock(&state.pending).clone() else { return Ok(None) };
    let engine = state.engine.clone();
    blocking(move || engine.open(&path, password).map(Some)).await
}

#[tauri::command]
async fn render_page(state: State<'_, App>, page: u32, width: u32) -> Cmd<Response> {
    let engine = state.engine.clone();
    blocking(move || engine.render(page, width).map(Response::new)).await
}

#[tauri::command]
async fn get_page(state: State<'_, App>, page: u32, force_ocr: bool) -> Cmd<PageData> {
    let engine = state.engine.clone();
    blocking(move || engine.page(page, force_ocr)).await
}

#[tauri::command]
async fn extract_all(app: AppHandle, state: State<'_, App>) -> Cmd<Summary> {
    let engine = state.engine.clone();
    blocking(move || {
        engine.extract_all(true, &|done, total| {
            let _ = app.emit("progress", (done, total));
        })
    })
    .await
}

#[tauri::command]
async fn cancel(state: State<'_, App>) -> Cmd<()> {
    state.engine.cancel();
    Ok(())
}

#[derive(Serialize)]
struct Results {
    pages: Vec<PageData>,
    orphans: Vec<ImageItem>,
    objects: Option<DocObjects>,
    failures: Vec<Failure>,
}

#[tauri::command]
async fn results(state: State<'_, App>) -> Cmd<Results> {
    let engine = state.engine.clone();
    blocking(move || {
        engine.objects()?;
        let mut store = engine.snapshot()?;
        let failures = store.failures();
        // Word boxes are only needed for the page on screen.
        store.pages.values_mut().for_each(|p| p.words.clear());
        Ok(Results { pages: store.pages.into_values().collect(), orphans: store.orphans, objects: store.objects, failures })
    })
    .await
}

#[tauri::command]
async fn failures(state: State<'_, App>) -> Cmd<Vec<Failure>> {
    Ok(state.engine.failures())
}

#[tauri::command]
async fn image_preview(state: State<'_, App>, page: Option<u32>, id: String) -> Cmd<Response> {
    let engine = state.engine.clone();
    blocking(move || engine.image_preview(page, &id).map(Response::new)).await
}

#[tauri::command]
async fn search(state: State<'_, App>, query: String) -> Cmd<Vec<Hit>> {
    let engine = state.engine.clone();
    blocking(move || engine.search(&query)).await
}

#[tauri::command]
async fn table_in(state: State<'_, App>, page: u32, rect: Rect) -> Cmd<Table> {
    let engine = state.engine.clone();
    blocking(move || engine.table_in(page, rect)).await
}

#[tauri::command]
async fn set_table(state: State<'_, App>, page: u32, index: usize, rows: Vec<Vec<String>>) -> Cmd<()> {
    state.engine.set_table(page, index, rows)
}

fn put(state: &App, clip: Clip) -> Cmd<()> {
    let mut slot = lock(&state.clipboard);
    if slot.is_none() {
        *slot = Some(Clipboard::new().map_err(|e| format!("the clipboard is unavailable: {e}"))?);
    }
    let Some(board) = slot.as_mut() else { return Err("the clipboard is unavailable".into()) };
    match clip {
        Clip::Image { width, height, rgba } => board.set_image(ImageData { width: width as usize, height: height as usize, bytes: Cow::Owned(rgba) }),
        Clip::Rich { html, text } => board.set_html(html, Some(text)),
        Clip::Files(files) => board.set().file_list(&files),
    }
    .map_err(|e| format!("could not copy: {e}"))
}

#[derive(Serialize)]
struct Copied {
    missing_pages: Vec<u32>,
}

#[tauri::command]
async fn copy_items(app: AppHandle, items: Vec<ItemRef>) -> Cmd<Copied> {
    blocking(move || {
        let state = app.state::<App>();
        // Document objects may not be loaded yet.
        state.engine.objects()?;
        let store = state.engine.snapshot()?;
        let clip = export::clipboard(&store, &items, &state.engine.scratch()?)?;
        put(&state, clip)?;
        // "Copy all" must say so when some pages have not been extracted.
        let whole = items.iter().any(|i| i.page.is_none() && i.index.is_none() && matches!(i.kind.as_str(), "text" | "image" | "table"));
        Ok(Copied { missing_pages: if whole { store.missing_pages() } else { Vec::new() } })
    })
    .await
}

#[tauri::command]
async fn copy_region(app: AppHandle, page: u32, rect: Rect) -> Cmd<()> {
    blocking(move || {
        let state = app.state::<App>();
        let path = state.engine.region(page, rect, 300.0)?;
        let (width, height, rgba) = export::load_rgba(&path)?;
        put(&state, Clip::Image { width, height, rgba })
    })
    .await
}

#[tauri::command]
async fn save_region(app: AppHandle, page: u32, rect: Rect) -> Cmd<Option<String>> {
    blocking(move || {
        let state = app.state::<App>();
        let rendered = state.engine.region(page, rect, 300.0)?;
        let Some(dest) = save_path(&app, &format!("page-{}-region.png", page + 1), "png") else { return Ok(None) };
        std::fs::copy(rendered, &dest).map_err(|e| e.to_string())?;
        Ok(Some(dest.display().to_string()))
    })
    .await
}

/// Exports the selection (everything when `items` is empty). Returns `None` if cancelled.
#[tauri::command]
async fn export_items(app: AppHandle, items: Vec<ItemRef>, format: String) -> Cmd<Option<Report>> {
    blocking(move || {
        let state = app.state::<App>();
        state.engine.objects()?;
        let store = state.engine.snapshot()?;
        let dest = if export::is_single_file(&format) {
            let stem = pdfx_core::sanitize::file_name(store.info.file_name.trim_end_matches(".pdf"));
            save_path(&app, &format!("{stem}.{format}"), &format)
        } else {
            folder_path(&app)
        };
        let Some(dest) = dest else { return Ok(None) };
        export::export(&store, &items, &format, &dest).map(Some)
    })
    .await
}

pub fn run(file: Option<PathBuf>) {
    clean_stale_temp();
    let program = std::env::current_exe().expect("the application must know its own path");
    let resources = resources::find().expect("the application folder could not be read");
    let engine = Arc::new(Engine::new(Launcher { program, args: vec!["--worker".into()], resources }));

    let app = tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .manage(App { engine, pending: Mutex::new(file), clipboard: Mutex::new(None) })
        .invoke_handler(tauri::generate_handler![
            choose_file, open_document, render_page, get_page, extract_all, cancel, results, failures,
            image_preview, search, table_in, set_table, copy_items, copy_region, save_region, export_items
        ])
        .setup(|app| {
            let config = app.config().app.windows.first().ok_or("no window configured")?.clone();
            WebviewWindowBuilder::from_config(app.handle(), &config)?
                // The window shows only the bundled interface.
                .on_navigation(|url| url.scheme() == "tauri" || url.host_str() == Some("tauri.localhost"))
                .build()?;
            Ok(())
        })
        .on_window_event(|window, event| {
            if let WindowEvent::DragDrop(DragDropEvent::Drop { paths, .. }) = event {
                let pdf = paths.iter().find(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("pdf")));
                if let Some(path) = pdf.or(paths.first()) {
                    *lock(&window.state::<App>().pending) = Some(path.clone());
                    let _ = window.emit("file-chosen", ());
                }
            }
        })
        .build(tauri::generate_context!())
        .expect("the application could not start");

    app.run(|handle, event| match event {
        tauri::RunEvent::Exit => handle.state::<App>().engine.shutdown(),
        #[cfg(target_os = "macos")]
        tauri::RunEvent::Opened { urls } => {
            if let Some(path) = urls.iter().find_map(|u| u.to_file_path().ok()) {
                *lock(&handle.state::<App>().pending) = Some(path);
                let _ = handle.emit("file-chosen", ());
            }
        }
        _ => {}
    });
}
