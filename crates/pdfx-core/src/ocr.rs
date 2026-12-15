//! OCR through the bundled Tesseract executable. A separate process keeps a Tesseract
//! crash or hang away from the app.
use crate::model::{Rect, Word};
use std::io::Read;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

pub const DPI: f32 = 300.0;
const TIMEOUT: Duration = Duration::from_secs(120);

pub struct Ocr {
    pub program: PathBuf,
    pub tessdata: PathBuf,
}

impl Ocr {
    /// Recognizes a grayscale page image. Returns text and word boxes in page points.
    /// `layout` is Tesseract's page segmentation mode.
    pub fn run(&self, image: &image::GrayImage, work_dir: &std::path::Path, layout: u8) -> Result<(String, Vec<Word>), String> {
        let input = work_dir.join(format!("ocr-{}.pgm", std::process::id()));
        image.save_with_format(&input, image::ImageFormat::Pnm).map_err(|e| e.to_string())?;
        let result = self.run_file(&input, layout);
        let _ = std::fs::remove_file(&input);
        result
    }

    fn run_file(&self, input: &std::path::Path, layout: u8) -> Result<(String, Vec<Word>), String> {
        let mut cmd = Command::new(&self.program);
        cmd.arg(input)
            .arg("stdout")
            .arg("--tessdata-dir")
            .arg(&self.tessdata)
            .args(["-l", "eng", "--dpi", "300", "-c", "tessedit_create_tsv=1"])
            .args(["--psm", &layout.to_string()])
            .env("OMP_THREAD_LIMIT", "1")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
        }
        let mut child = cmd.spawn().map_err(|e| format!("OCR engine could not start ({}): {e}", self.program.display()))?;
        let mut stdout = child.stdout.take().ok_or("no OCR output")?;
        let reader = std::thread::spawn(move || {
            let mut s = String::new();
            stdout.read_to_string(&mut s).map(|_| s)
        });
        let start = Instant::now();
        loop {
            match child.try_wait().map_err(|e| e.to_string())? {
                Some(status) if status.success() => break,
                Some(status) => return Err(format!("OCR engine failed: {status}")),
                None if start.elapsed() > TIMEOUT => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err("OCR timed out".into());
                }
                None => std::thread::sleep(Duration::from_millis(20)),
            }
        }
        let tsv = reader.join().map_err(|_| "OCR reader failed")?.map_err(|e| e.to_string())?;
        Ok(parse_tsv(&tsv))
    }
}

/// Tesseract already orders words by block, paragraph and line.
pub fn parse_tsv(tsv: &str) -> (String, Vec<Word>) {
    let scale = 72.0 / DPI;
    let mut text = String::new();
    let mut words = Vec::new();
    let mut last: Option<(u32, u32, u32)> = None;
    for row in tsv.lines() {
        let c: Vec<&str> = row.split('\t').collect();
        if c.len() < 12 || c[0] != "5" || c[11].trim().is_empty() {
            continue;
        }
        let n = |i: usize| c[i].parse::<f32>().unwrap_or(0.0);
        let key = (n(2) as u32, n(3) as u32, n(4) as u32);
        match last {
            Some(k) if k == key => text.push(' '),
            Some(k) if (k.0, k.1) == (key.0, key.1) => text.push('\n'),
            Some(_) => text.push_str("\n\n"),
            None => {}
        }
        last = Some(key);
        text.push_str(c[11]);
        let (x, y, w, h) = (n(6), n(7), n(8), n(9));
        words.push(Word { text: c[11].to_string(), rect: Rect::new(x * scale, y * scale, (x + w) * scale, (y + h) * scale) });
    }
    (text, words)
}
