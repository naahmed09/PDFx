# PDFx

A desktop app (macOS and Windows) that opens a PDF and lets you copy or export everything in it.
The core is Rust, the interface is Tauri 2 with plain TypeScript, and it works with no network.

## Status of this code

| Verified | Not yet verified |
|---|---|
| Linux: core tests, 16 feature checks, 11 window tests with no network, crash recovery | Signing with a Developer ID or Windows certificate, and notarization |
| macOS (Apple silicon, GitHub runner): universal `.dmg` built, installed, 16 feature checks with networking denied | Running on an Intel Mac |
| Windows (GitHub runner): `.exe` and `.msi` built; `.exe` installed, 16 feature checks with the app blocked by the firewall | Installing from the `.msi` |
| | Pasting into Excel, Google Sheets and Word; native dialogs; drag and drop |

Use the checklist at the end for what has not been verified.

## Features

- **Text** per page and whole document, with multi-column reading order; selectable on the page.
- **Images** at original resolution. JPEG and JPEG 2000 keep their original bytes; others become PNG,
  with transparency. Inline images and images inside form XObjects are included, as are images
  stored in the file but not drawn on any page.
- **Region tool:** drag a box, then copy or save a 300 DPI PNG, or detect a table inside it.
- **Tables:** ruled and borderless detection, with an editable preview.
- **Metadata, bookmarks, links, annotations, form fields, attachments, fonts, signature details.**
- **Watermarks** (light or see-through, diagonal or oversized) are left out of text and tables. On scans,
  light gray is whitened before OCR, so very faint real text can be skipped. Check results against the page.
- **OCR** (English) for scanned pages, labelled as OCR output. "Scan text" forces it on any page.
- **Copy:** images paste as bitmaps; tables are put on the clipboard as HTML and tab-separated text.
- **Export** selected or all: TXT, Markdown, JSON, CSV, XLSX, PNG, JPEG, original files, or a ZIP with
  `manifest.json` (SHA-256 of every file, problems, missing pages, `complete` flag).

Shortcuts (Cmd on macOS, Ctrl on Windows): `O` open, `F` search, `C` copy selected, `A` select all in the
tab, `E` export selected, `Shift+E` export all, `+`/`-` zoom. Arrows or Page Up/Down change page.

## How it works

```
Window (TypeScript) -> Tauri commands -> worker processes (same executable, --worker)
                                           pdfx-core: PDFium + lopdf, tesseract subprocess
```

PDFium is C++, so it runs in child processes: one draws pages, one reads the page on screen, one
extracts the document. If one crashes or exceeds its time limit, it is restarted, the page is skipped
and the failure is listed. Cancel stops the extraction process at once.

```
crates/pdfx-core/   model, layout (reading order), tables, images, objects, ocr, export, engine, worker
src-tauri/          shell, commands, clipboard, bundle configuration
src/                interface
tests/fixtures/     sample PDFs and their generator
tests/e2e/          window tests
scripts/            dependencies, Tesseract build, offline and install tests
```

## Offline and safety

- No networking crate, plugin, telemetry or updater. `scripts/check-offline.sh` fails the build if
  one appears. (`http` and `url` are type-only libraries that Tauri uses internally.)
- Content Security Policy allows only bundled files and Tauri IPC. Navigation away is refused.
- PDFium is the non-V8 build, so it has no JavaScript engine. Links are only copied.
- PDF strings are inserted as text nodes, never as HTML. The window cannot pass file paths for writing.
- Attachment names are sanitized; nothing is opened or made executable.
- Spreadsheet formula injection is neutralized in CSV and clipboard output (a leading `'` is added);
  XLSX cells are always strings.
- Encrypted files ask for a password. If a file forbids copying, viewing works but extraction is
  refused until the owner password is entered.
- Extracted images and attachments are cached in a private temporary folder, removed on exit (or
  after a day, if the app was killed).

## Build

You need Node 22, stable Rust, CMake and git. The build machine needs internet access **once** for
packages, PDFium, the OCR sources and language data. The installed app never does.

macOS (Xcode command line tools):

```sh
rustup target add aarch64-apple-darwin x86_64-apple-darwin
npm ci
scripts/fetch-deps.sh mac-univ
scripts/prepare-bundle.sh macos
npx tauri build --target universal-apple-darwin --bundles app,dmg
# -> target/universal-apple-darwin/release/bundle/dmg/
```

Windows (Visual Studio 2022 C++ tools, run in Git Bash):

```sh
npm ci
scripts/fetch-deps.sh win-x64
scripts/prepare-bundle.sh windows
npx tauri build
# -> target/release/bundle/nsis/ and msi/
```

The WebView2 offline installer is embedded (`offlineInstaller`), which adds roughly 130 MB or more.
Tauri downloads it at build time. Windows 7/8 and Windows on ARM are not targeted.

## Signing and notarization

**macOS.** You need an Apple Developer ID Application certificate. Set these before `tauri build`
(or add them as repository secrets; `APPLE_CERTIFICATE` is the base64 of the exported `.p12`):

```
APPLE_CERTIFICATE  APPLE_CERTIFICATE_PASSWORD  APPLE_SIGNING_IDENTITY="Developer ID Application: NAME (TEAMID)"
APPLE_ID  APPLE_PASSWORD (app-specific password)  APPLE_TEAM_ID
```

Tauri signs the app, the bundled `libpdfium.dylib` and `tesseract`, submits to Apple and staples the
ticket. Check the result:

```sh
codesign --verify --deep --strict --verbose=2 "PDFx.app"
spctl -a -vv "PDFx.app"
xcrun stapler validate "PDFx.app"
xcrun notarytool submit "PDFx_1.0.0_universal.dmg" --apple-id "$APPLE_ID" \
  --password "$APPLE_PASSWORD" --team-id "$APPLE_TEAM_ID" --wait
xcrun stapler staple "PDFx_1.0.0_universal.dmg"
```

The last two commands notarize the disk image itself, so it opens cleanly on an offline Mac.

**Windows.** Add `WINDOWS_CERTIFICATE` (base64 `.pfx`) and `WINDOWS_CERTIFICATE_PASSWORD` as secrets.
The workflow signs the finished installers. To also sign the program files inside them, set
`bundle.windows.certificateThumbprint`, `digestAlgorithm` and `timestampUrl` in `tauri.conf.json`
with the certificate imported into the build machine's store. Certificates held in hardware or a
cloud service need that provider's signing command (`bundle.windows.signCommand`). Timestamping
contacts a server, at build time only.

## Tests

```sh
scripts/fetch-deps.sh linux-x64 && scripts/build-tesseract.sh vendor/tesseract/bin/tesseract
source scripts/env.sh
cargo test -p pdfx-core                 # unit and feature tests
scripts/offline-ui-test.sh              # Linux: window tests with no network (root or user namespaces)
scripts/check-offline.sh                # no networking code
python3 tests/fixtures/make_fixtures.py # only to regenerate the samples
```

`tauri-driver` (`cargo install tauri-driver --locked`), `webkit2gtk-driver`, `xvfb` and `xclip` are
needed for the window tests.

**Installed-app tests.** The app has a `--selftest <fixtures> <report>` mode that runs all feature
checks with the components actually installed:

- `scripts/test-install-macos.sh app.dmg` installs from the disk image and runs it under a sandbox
  that denies all networking.
- `scripts\test-install-windows.ps1 setup.exe` (elevated) installs silently and runs it with the
  app's and OCR engine's outbound traffic blocked. This is weaker than an unplugged machine.

### Manual checklist: a computer that has never been online

Use a fresh VM with its network adapter removed, for Windows 10/11 and for macOS.

1. Copy the installer by USB and install. On Windows, confirm WebView2 installs without a prompt to download.
2. Open each file in `tests/fixtures` by the Open button, drag and drop, and "Open with".
3. `multicolumn.pdf`: select text on the page; left column copies before right. Click bookmarks. Copy a link.
4. `images.pdf`: copy one image and paste into Paint or Preview (check transparency); copy several into Word.
5. `tables.pdf`: fix a cell, copy, paste into Excel and (on another machine) Google Sheets as cells.
6. `tables.pdf`: use Select area on the red chart; copy and save the PNG.
7. `scanned.pdf` shows the OCR label. `encrypted.pdf` opens with `secret`; `restricted.pdf` refuses to copy.
8. `attachments.pdf`: save an attachment; confirm nothing ran.
9. Export each format. Open the XLSX in Excel and the ZIP's manifest.
10. `large.pdf`: scroll thumbnails during extraction, then Cancel.
11. Try every shortcut, and switch the OS between light and dark mode.
12. With a network monitor on a connected machine, confirm the app opens no connections.

## Limitations

- **Signatures** are described, **not cryptographically verified**.
- **Reading order** is inferred from positions. Unusual layouts, sidebars, right-to-left and vertical
  text may come out in the wrong order.
- **Tables** are inferred. Merged cells are not preserved, and narrow columns may be merged: use the
  editor or draw a box around the table. Tables on scans are less reliable.
- **Images** that use unusual color spaces are decoded by PDFium. CMYK PNG conversion is approximate.
  Original CCITT and JBIG2 streams are not saved as files.
- **Vector graphics** export as PNG, not SVG (PDFium has no SVG output).
- **Clipboard** holds one bitmap; several images are copied as HTML, which some programs ignore.
- **OCR** is English only and runs at 300 DPI. A page counts as scanned when it has almost no text and
  images cover over half of it; use "Scan text" otherwise.
- **Fonts** that a PDF does not embed are substituted from the operating system.
- **XFA forms** (dynamic Adobe forms) are not supported.
- **Damaged files:** repaired where possible, and reported. Some damage cannot be detected.
- **Very large files** are read into memory by each worker.
- **Operating system traffic:** the app makes no network calls, but WebView2 and macOS may do their
  own (for example certificate checks). Block the app at the firewall if that matters.

## Third-party components

PDFium (BSD-style/Apache-2.0), Tesseract and its English data (Apache-2.0), Leptonica (BSD-style).
Their licenses are bundled with the app.
