#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod commands;
mod resources;

use pdfx_core::engine::Launcher;
use pdfx_core::selftest::{self, Env};
use pdfx_core::worker;
use std::io::Write;
use std::path::PathBuf;

/// `pdfx --selftest <fixtures folder> <report file>` checks every feature using the
/// components bundled in this installation.
fn selftest_mode(fixtures: PathBuf, report: PathBuf) -> i32 {
    let run = || -> Result<usize, String> {
        let program = std::env::current_exe().map_err(|e| e.to_string())?;
        let env = Env {
            launcher: Launcher { program, args: vec!["--worker".into()], resources: resources::find()? },
            fixtures,
            out: std::env::temp_dir().join(format!("pdfx-selftest-{}", std::process::id())),
        };
        let mut file = std::fs::File::create(&report).map_err(|e| e.to_string())?;
        let failed = selftest::run_all(&env, |line| {
            println!("{line}");
            let _ = writeln!(file, "{line}");
        });
        let _ = std::fs::remove_dir_all(&env.out);
        Ok(failed)
    };
    match run() {
        Ok(0) => 0,
        Ok(_) => 1,
        Err(e) => {
            let _ = std::fs::write(&report, format!("FAIL  {e}\n"));
            eprintln!("{e}");
            1
        }
    }
}

fn main() {
    let args: Vec<std::ffi::OsString> = std::env::args_os().skip(1).collect();
    match args.first().and_then(|a| a.to_str()) {
        Some("--worker") => worker::serve(),
        Some("--selftest") if args.len() == 3 => std::process::exit(selftest_mode((&args[1]).into(), (&args[2]).into())),
        first => {
            // A file path opens that file ("Open with" on Windows).
            let file = first.filter(|a| !a.starts_with('-')).map(PathBuf::from).filter(|p| p.is_file());
            commands::run(file)
        }
    }
}
