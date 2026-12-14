//! Parent side: owns the worker processes, the extracted results and cancellation.
use crate::model::*;
use crate::worker::{Request, Resources, MARK};
use serde::de::DeserializeOwned;
use serde::Serialize;
use serde_json::Value;
use std::collections::{BTreeMap, HashSet};
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

pub const RESTRICTED: &str = "RESTRICTED";
const OPEN_TIMEOUT: Duration = Duration::from_secs(180);
const PAGE_TIMEOUT: Duration = Duration::from_secs(180);

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

/// How to start a worker: a program that calls `worker::serve`.
#[derive(Clone, Debug)]
pub struct Launcher {
    pub program: PathBuf,
    pub args: Vec<String>,
    pub resources: Resources,
}

struct Proc {
    stdin: ChildStdin,
    lines: Receiver<String>,
}

enum CallError {
    /// The process died or hung.
    Crashed(String),
    Failed(String),
}

struct Worker {
    launcher: Launcher,
    proc: Option<Proc>,
    child: Arc<Mutex<Option<Child>>>,
    open: Option<Request>,
}

impl Worker {
    fn new(launcher: Launcher) -> Worker {
        Worker { launcher, proc: None, child: Default::default(), open: None }
    }

    fn kill(child: &Mutex<Option<Child>>) {
        if let Some(mut c) = lock(child).take() {
            let _ = c.kill();
            let _ = c.wait();
        }
    }

    fn stop(&mut self) {
        self.proc = None;
        Self::kill(&self.child);
    }

    fn start(&mut self) -> Result<(), CallError> {
        self.stop();
        let l = &self.launcher;
        let mut cmd = Command::new(&l.program);
        cmd.args(&l.args).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null());
        for (k, v) in l.resources.to_env() {
            cmd.env(k, v);
        }
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x0800_0000);
        }
        let mut child = cmd.spawn().map_err(|e| CallError::Failed(format!("cannot start the PDF worker: {e}")))?;
        let (stdin, stdout) = match (child.stdin.take(), child.stdout.take()) {
            (Some(i), Some(o)) => (i, o),
            _ => return Err(CallError::Failed("worker pipes are unavailable".into())),
        };
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            for line in BufReader::new(stdout).lines() {
                let Ok(line) = line else { break };
                if let Some(at) = line.find(MARK) {
                    if tx.send(line[at + MARK.len()..].to_string()).is_err() {
                        break;
                    }
                }
            }
        });
        *lock(&self.child) = Some(child);
        self.proc = Some(Proc { stdin, lines: rx });
        Ok(())
    }

    fn send(&mut self, req: &Request, timeout: Duration) -> Result<Value, CallError> {
        let proc = self.proc.as_mut().ok_or_else(|| CallError::Crashed("worker is not running".into()))?;
        let line = serde_json::to_string(req).map_err(|e| CallError::Failed(e.to_string()))?;
        let sent = writeln!(proc.stdin, "{line}").and_then(|_| proc.stdin.flush());
        let reply = match sent {
            Err(_) => Err("the PDF engine stopped unexpectedly".to_string()),
            Ok(()) => proc.lines.recv_timeout(timeout).map_err(|e| match e {
                RecvTimeoutError::Timeout => "the PDF engine timed out".to_string(),
                RecvTimeoutError::Disconnected => "the PDF engine crashed".to_string(),
            }),
        };
        match reply {
            Ok(r) => {
                let mut v: Value = serde_json::from_str(&r).map_err(|e| CallError::Failed(e.to_string()))?;
                if let Some(e) = v.get("err").and_then(Value::as_str) {
                    return Err(CallError::Failed(e.to_string()));
                }
                Ok(v.get_mut("ok").map(Value::take).unwrap_or(Value::Null))
            }
            Err(e) => {
                self.stop();
                Err(CallError::Crashed(e))
            }
        }
    }

    /// Sends a request, restarting and reopening the document if the worker is gone.
    fn call<T: DeserializeOwned>(&mut self, req: Request, timeout: Duration) -> Result<T, String> {
        let text = |e| match e {
            CallError::Crashed(s) | CallError::Failed(s) => s,
        };
        if self.proc.is_none() {
            let open = self.open.clone().ok_or("no document is open")?;
            self.start().map_err(text)?;
            self.send(&open, OPEN_TIMEOUT).map_err(text)?;
        }
        let v = self.send(&req, timeout).map_err(text)?;
        serde_json::from_value(v).map_err(|e| e.to_string())
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Everything extracted so far.
#[derive(Clone, Default)]
pub struct Store {
    pub info: DocInfo,
    pub pages: BTreeMap<u32, PageData>,
    pub objects: Option<DocObjects>,
    pub orphans: Vec<ImageItem>,
    /// Failures outside any one extracted page (for example a failed render).
    pub extra: Vec<Failure>,
}

impl Store {
    pub fn failures(&self) -> Vec<Failure> {
        let mut out = self.info.failures.clone();
        out.extend(self.pages.values().flat_map(|p| p.failures.clone()));
        out.extend(self.objects.iter().flat_map(|o| o.failures.clone()));
        out.extend(self.extra.clone());
        out
    }
    pub fn missing_pages(&self) -> Vec<u32> {
        (0..self.info.page_count).filter(|i| !self.pages.contains_key(i)).collect()
    }
}

#[derive(Debug, Serialize)]
pub struct Summary {
    pub cancelled: bool,
    pub pages_done: u32,
    pub page_count: u32,
    pub failures: Vec<Failure>,
}

#[derive(Debug, Serialize)]
pub struct Hit {
    pub page: u32,
    pub snippet: String,
    pub ocr: bool,
}

struct Temp(PathBuf);
impl Drop for Temp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn private_dir(path: &Path) -> std::io::Result<()> {
    let mut b = std::fs::DirBuilder::new();
    b.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        b.mode(0o700);
    }
    b.create(path)
}

/// Removes temporary folders left behind by a run that did not exit cleanly.
pub fn clean_stale_temp() {
    let Ok(entries) = std::fs::read_dir(std::env::temp_dir()) else { return };
    for e in entries.flatten() {
        let old = e.metadata().and_then(|m| m.modified()).is_ok_and(|t| t.elapsed().is_ok_and(|a| a > Duration::from_secs(86_400)));
        if old && e.file_name().to_string_lossy().starts_with("pdfx-session-") {
            let _ = std::fs::remove_dir_all(e.path());
        }
    }
}

pub struct Engine {
    /// Draws pages and thumbnails only, so the view never waits on OCR.
    view: Mutex<Worker>,
    /// Text of the page on screen.
    reader: Mutex<Worker>,
    /// Allows one whole-document extraction at a time.
    running: Mutex<()>,
    bulk: Mutex<Worker>,
    bulk_child: Arc<Mutex<Option<Child>>>,
    store: Mutex<Store>,
    temp: Mutex<Option<Temp>>,
    cancel: AtomicBool,
    /// Bumped on every open so late results from an earlier document are dropped.
    generation: AtomicU64,
}

impl Engine {
    pub fn new(launcher: Launcher) -> Engine {
        let bulk = Worker::new(launcher.clone());
        Engine {
            reader: Mutex::new(Worker::new(launcher.clone())),
            running: Default::default(),
            view: Mutex::new(Worker::new(launcher)),
            bulk_child: bulk.child.clone(),
            bulk: Mutex::new(bulk),
            store: Default::default(),
            temp: Default::default(),
            cancel: AtomicBool::new(false),
            generation: AtomicU64::new(0),
        }
    }

    pub fn open(&self, path: &Path, password: Option<String>) -> Result<DocInfo, String> {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
        let dir = std::env::temp_dir().join(format!("pdfx-session-{}-{}-{nanos}", std::process::id(), COUNTER.fetch_add(1, Ordering::SeqCst)));
        private_dir(&dir).map_err(|e| e.to_string())?;
        let temp = Temp(dir.clone());

        let request = |sub: &str| Request::Open { path: path.to_path_buf(), password: password.clone(), out: dir.join(sub) };
        let mut probe = Worker::new(lock(&self.view).launcher.clone());
        probe.open = Some(request("view"));
        let text = |e| match e {
            CallError::Crashed(s) | CallError::Failed(s) => s,
        };
        probe.start().map_err(text)?;
        let info: DocInfo = serde_json::from_value(probe.send(&request("view"), OPEN_TIMEOUT).map_err(text)?).map_err(|e| e.to_string())?;

        // Only now that the new file opened, replace the old document.
        self.cancel();
        let generation = self.generation.fetch_add(1, Ordering::SeqCst) + 1;
        *lock(&self.view) = probe;
        {
            let mut reader = lock(&self.reader);
            reader.stop();
            reader.open = Some(request("reader"));
        }
        {
            let mut bulk = lock(&self.bulk);
            bulk.stop();
            bulk.child = self.bulk_child.clone();
            bulk.open = Some(request("bulk"));
        }
        *lock(&self.store) = Store { info: info.clone(), ..Default::default() };
        *lock(&self.temp) = Some(temp);
        debug_assert_eq!(generation, self.generation.load(Ordering::SeqCst));
        Ok(info)
    }

    pub fn info(&self) -> DocInfo {
        lock(&self.store).info.clone()
    }

    /// Refuses to hand out content when the document's permissions forbid copying.
    pub fn ensure_extract(&self) -> Result<(), String> {
        let store = lock(&self.store);
        if store.info.page_count == 0 {
            Err("no document is open".into())
        } else if !store.info.permissions.can_extract {
            Err(RESTRICTED.into())
        } else {
            Ok(())
        }
    }

    pub fn render(&self, page: u32, width: u32) -> Result<Vec<u8>, String> {
        let path: Result<PathBuf, String> = lock(&self.view).call(Request::Render { page, width }, PAGE_TIMEOUT);
        match path {
            Ok(p) => {
                let bytes = std::fs::read(&p).map_err(|e| e.to_string());
                let _ = std::fs::remove_file(p);
                bytes
            }
            Err(e) => {
                let f = Failure::new(Some(page), "page rendering", &e);
                let mut s = lock(&self.store);
                if !s.extra.contains(&f) {
                    s.extra.push(f);
                }
                Err(e)
            }
        }
    }

    pub fn region(&self, page: u32, rect: Rect, dpi: f32) -> Result<PathBuf, String> {
        self.ensure_extract()?;
        lock(&self.view).call(Request::Region { page, rect, dpi }, PAGE_TIMEOUT)
    }

    fn extract_on(&self, worker: &Mutex<Worker>, page: u32, ocr: bool, force_ocr: bool) -> PageData {
        let result: Result<PageData, String> = lock(worker).call(Request::Page { page, ocr, force_ocr }, PAGE_TIMEOUT);
        result.unwrap_or_else(|e| {
            let (width, height) = lock(&self.store).info.page_sizes.get(page as usize).copied().unwrap_or((612.0, 792.0));
            PageData { index: page, width, height, failures: vec![Failure::new(Some(page), "whole page skipped", e)], ..Default::default() }
        })
    }

    /// One page, from the cache when possible.
    /// Stores new page data without discarding tables the user added or corrected.
    fn remember(&self, mut data: PageData) -> PageData {
        let mut s = lock(&self.store);
        if let Some(old) = s.pages.get(&data.index) {
            for (i, t) in old.tables.iter().enumerate().filter(|(_, t)| t.method == "edited" || t.method == "region") {
                match data.tables.get_mut(i) {
                    Some(slot) if slot.rect == t.rect => *slot = t.clone(),
                    _ => data.tables.push(t.clone()),
                }
            }
        }
        s.pages.insert(data.index, data.clone());
        data
    }

    pub fn page(&self, page: u32, force_ocr: bool) -> Result<PageData, String> {
        self.ensure_extract()?;
        let generation = self.generation.load(Ordering::SeqCst);
        if !force_ocr {
            if let Some(p) = lock(&self.store).pages.get(&page) {
                if !(p.scanned && p.source != TextSource::Ocr) {
                    return Ok(p.clone());
                }
            }
        }
        if page >= lock(&self.store).info.page_count {
            return Err("no such page".into());
        }
        let data = self.extract_on(&self.reader, page, true, force_ocr);
        if self.generation.load(Ordering::SeqCst) != generation {
            return Ok(data);
        }
        Ok(self.remember(data))
    }

    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::SeqCst);
        // Stops the page in progress immediately.
        Worker::kill(&self.bulk_child);
    }

    /// Extracts every page and all document objects in the background worker.
    pub fn extract_all(&self, ocr: bool, progress: &(dyn Fn(u32, u32) + Sync)) -> Result<Summary, String> {
        self.ensure_extract()?;
        let _one_at_a_time = lock(&self.running);
        self.cancel.store(false, Ordering::SeqCst);
        let generation = self.generation.load(Ordering::SeqCst);
        let stopped = || self.cancel.load(Ordering::SeqCst) || self.generation.load(Ordering::SeqCst) != generation;
        let count = lock(&self.store).info.page_count;

        for page in 0..count {
            if stopped() {
                break;
            }
            let done = lock(&self.store).pages.get(&page).is_some_and(|p| !(ocr && p.scanned && p.source != TextSource::Ocr));
            if !done {
                let data = self.extract_on(&self.bulk, page, ocr, false);
                // A page interrupted by Cancel is not a failed page.
                if stopped() {
                    break;
                }
                self.remember(data);
            }
            progress(page + 1, count);
        }

        if !stopped() && lock(&self.store).objects.is_none() {
            let result: Result<DocObjects, String> = lock(&self.bulk).call(Request::Objects, PAGE_TIMEOUT);
            let objects = result.unwrap_or_else(|e| DocObjects { failures: vec![Failure::new(None, "document objects", e)], ..Default::default() });
            if !stopped() {
                lock(&self.store).objects = Some(objects);
            }
        }
        if !stopped() {
            let seen: HashSet<String> = lock(&self.store).pages.values().flat_map(|p| p.images.iter().map(|i| i.id.clone())).collect();
            let result: Result<(Vec<ImageItem>, Vec<Failure>), String> =
                lock(&self.bulk).call(Request::Orphans { seen: seen.into_iter().collect() }, PAGE_TIMEOUT);
            let mut s = lock(&self.store);
            match result {
                Ok((items, failures)) => {
                    s.orphans = items;
                    for f in failures {
                        if !s.extra.contains(&f) {
                            s.extra.push(f);
                        }
                    }
                }
                Err(e) => s.extra.push(Failure::new(None, "unplaced images", e)),
            }
        }
        let cancelled = stopped();
        lock(&self.bulk).stop();
        let s = lock(&self.store);
        Ok(Summary { cancelled, pages_done: s.pages.len() as u32, page_count: count, failures: s.failures() })
    }

    /// Document-level objects, without waiting for all pages.
    pub fn objects(&self) -> Result<DocObjects, String> {
        self.ensure_extract()?;
        if let Some(o) = &lock(&self.store).objects {
            return Ok(o.clone());
        }
        let o: DocObjects = lock(&self.view).call(Request::Objects, PAGE_TIMEOUT)?;
        lock(&self.store).objects = Some(o.clone());
        Ok(o)
    }

    pub fn table_in(&self, page: u32, rect: Rect) -> Result<Table, String> {
        let data = self.page(page, false)?;
        let table: Table = lock(&self.reader).call(Request::TableIn { page, rect, words: data.words }, PAGE_TIMEOUT)?;
        if let Some(p) = lock(&self.store).pages.get_mut(&page) {
            p.tables.push(table.clone());
        }
        Ok(table)
    }

    /// Stores the user's corrections to a table.
    pub fn set_table(&self, page: u32, index: usize, rows: Vec<Vec<String>>) -> Result<(), String> {
        let mut s = lock(&self.store);
        let t = s.pages.get_mut(&page).and_then(|p| p.tables.get_mut(index)).ok_or("no such table")?;
        t.rows = rows;
        t.method = "edited".into();
        Ok(())
    }

    /// A consistent copy of the results, for export and clipboard.
    pub fn snapshot(&self) -> Result<Store, String> {
        self.ensure_extract()?;
        Ok(lock(&self.store).clone())
    }

    pub fn failures(&self) -> Vec<Failure> {
        lock(&self.store).failures()
    }

    /// The preview file of an extracted image.
    pub fn image_preview(&self, page: Option<u32>, id: &str) -> Result<Vec<u8>, String> {
        self.ensure_extract()?;
        let path = {
            let s = lock(&self.store);
            let list = match page {
                Some(p) => s.pages.get(&p).map(|p| &p.images),
                None => Some(&s.orphans),
            };
            list.and_then(|l| l.iter().find(|i| i.id == id)).map(|i| i.preview.clone()).ok_or("no such image")?
        };
        std::fs::read(path).map_err(|e| e.to_string())
    }

    /// A folder inside the session's temporary directory.
    pub fn scratch(&self) -> Result<PathBuf, String> {
        lock(&self.temp).as_ref().map(|t| t.0.join("clipboard")).ok_or_else(|| "no document is open".into())
    }

    /// Case-insensitive search over the text extracted so far.
    pub fn search(&self, query: &str) -> Result<Vec<Hit>, String> {
        self.ensure_extract()?;
        let q: Vec<char> = query.split_whitespace().collect::<Vec<_>>().join(" ").chars().flat_map(char::to_lowercase).collect();
        let mut hits = Vec::new();
        if q.is_empty() {
            return Ok(hits);
        }
        for p in lock(&self.store).pages.values() {
            let flat: Vec<char> = p.text.split_whitespace().collect::<Vec<_>>().join(" ").chars().collect();
            // One lowercase character per original character keeps positions aligned.
            let low: Vec<char> = flat.iter().map(|c| c.to_lowercase().next().unwrap_or(*c)).collect();
            let mut at = 0;
            while at + q.len() <= low.len() && hits.len() < 1000 {
                if low[at..at + q.len()] == q[..] {
                    let a = at.saturating_sub(40);
                    let b = (at + q.len() + 40).min(flat.len());
                    hits.push(Hit { page: p.index, snippet: flat[a..b].iter().collect(), ocr: p.source == TextSource::Ocr });
                    at += q.len();
                } else {
                    at += 1;
                }
            }
        }
        Ok(hits)
    }

    /// Closes the document and deletes temporary files.
    pub fn shutdown(&self) {
        self.cancel();
        lock(&self.view).stop();
        lock(&self.reader).stop();
        lock(&self.bulk).stop();
        lock(&self.temp).take();
    }
}
