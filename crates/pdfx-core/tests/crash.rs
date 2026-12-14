//! Separate test binary: it changes the process environment.
use pdfx_core::engine::Launcher;
use pdfx_core::selftest::Env;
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

/// A native crash in the worker must cost one page, not the app. The hook that aborts the
/// worker exists only in debug builds.
#[test]
#[cfg(debug_assertions)]
fn a_crashing_page_is_skipped_and_reported() {
    let mut e = env("crash");
    // The hook is read by the child process only, so route it through a wrapper argument.
    std::env::set_var("PDFX_TEST_CRASH_PAGE", "1");
    e.launcher.args = vec!["--worker".into()];
    let engine = pdfx_core::engine::Engine::new(e.launcher);
    engine.open(&e.fixtures.join("broken-page.pdf"), None).unwrap();
    let summary = engine.extract_all(false, &|_, _| {}).unwrap();
    assert_eq!(summary.pages_done, 3);
    assert!(summary.failures.iter().any(|f| f.page == Some(1) && f.what == "whole page skipped"), "{:?}", summary.failures);
    assert!(engine.page(2, false).unwrap().text.contains("Healthy text on page 3"));
}
