import { listen } from "@tauri-apps/api/event";
import { api, type DocInfo, type Rect } from "./api";
import { $, el, whenVisible } from "./dom";
import { Panel, selection } from "./panel";

const MAC = navigator.platform.startsWith("Mac");

let doc: DocInfo | null = null;
let page = 0;
let zoom = 1.25; // CSS pixels per PDF point
let generation = 0; // changes with every opened file; stale replies are ignored
let pageRequest = 0;
let pageUrl = "";
let thumbUrls: string[] = [];
let region: Rect | null = null;

const panel = new Panel($("panel"), $("tabs"), {
  currentPage: () => page,
  goToPage: (p) => void goTo(p),
  report,
});

let toastTimer = 0;
function toast(message: string) {
  const t = $("toast");
  t.textContent = message;
  t.hidden = false;
  clearTimeout(toastTimer);
  toastTimer = window.setTimeout(() => (t.hidden = true), 4000);
}

function explain(error: unknown): string {
  const text = String(error);
  return text === "RESTRICTED" ? "This document does not permit copying or extraction." : text;
}

/** Runs an action and tells the user how it went. A `null` result means they cancelled. */
function report(action: Promise<unknown>, done?: string) {
  action.then(
    (result) => {
      if (result === null) return;
      const r = result as { failures?: unknown[]; missing_pages?: number[] } | undefined;
      const problems = (r?.failures?.length ?? 0) + (r?.missing_pages?.length ?? 0);
      if (done) toast(problems ? `${done}, with ${problems} problem(s). See the More tab or manifest.` : done);
      void showProblems();
    },
    (e) => toast(explain(e)),
  );
}

async function showProblems() {
  if (!doc) return;
  const list = await api.failures();
  panel.data.failures = list;
  $("problems").hidden = list.length === 0;
  $("problems").textContent = `${list.length} item(s) could not be extracted completely. Show details.`;
}

function askPassword(message: string): Promise<string | null> {
  const dialog = $<HTMLDialogElement>("password");
  const input = $<HTMLInputElement>("passwordinput");
  $("passwordmsg").textContent = message;
  input.value = "";
  dialog.returnValue = "cancel";
  dialog.showModal();
  input.focus();
  return new Promise((resolve) => dialog.addEventListener("close", () => resolve(dialog.returnValue === "ok" ? input.value : null), { once: true }));
}

async function openPending(password: string | null = null): Promise<void> {
  try {
    const info = await api.open(password);
    if (info) await loaded(info);
  } catch (e) {
    if (String(e) !== "PASSWORD") return toast(explain(e));
    const next = await askPassword(password === null ? "This PDF is encrypted." : "That password did not work. Try again.");
    if (next !== null) await openPending(next);
  }
}

async function choose() {
  if (await api.chooseFile()) await openPending();
}

async function loaded(info: DocInfo) {
  doc = info;
  generation++;
  page = 0;
  panel.reset();
  panel.restricted = !info.permissions.can_extract;
  document.title = `${info.file_name} – PDFx`;
  $("empty").hidden = true;
  document.body.classList.remove("nodoc");
  $("filename").textContent = info.file_name;
  $("filename").title = info.file_name;
  $("sheet").hidden = false;
  $("pagecount").textContent = `/ ${info.page_count}`;
  // Start with the whole page width visible.
  zoom = Math.max(0.4, Math.min(2, ($("viewer").clientWidth - 48) / info.page_sizes[0][0]));
  extraction = null;
  complete = false;
  buildThumbs();
  panel.render();
  await showPage();
  await showProblems();
  if (!panel.restricted) void extract();
}

let extraction: Promise<void> | null = null;
let complete = false;

/** Starts whole-document extraction, or returns the run already in progress. */
function extract(): Promise<void> {
  extraction ??= extractEverything().finally(() => (extraction = null));
  return extraction;
}

async function extractEverything() {
  const mine = generation;
  const bar = $<HTMLProgressElement>("bar");
  $("progress").hidden = false;
  bar.value = 0;
  $("progresstext").textContent = "Extracting…";
  try {
    const summary = await api.extractAll();
    if (mine !== generation) return;
    panel.data = await api.results();
    if (mine !== generation) return;
    complete = !summary.cancelled && summary.pages_done === summary.page_count;
    if (summary.cancelled) toast(`Stopped after ${summary.pages_done} of ${summary.page_count} pages. Other pages load when viewed.`);
    // Do not redraw while the user is typing in a table cell.
    if (!(document.activeElement as HTMLElement | null)?.isContentEditable && !panel.hits) panel.render();
    document.body.dataset.ready = "true";
  } catch (e) {
    toast(explain(e));
  } finally {
    if (mine === generation) {
      $("progress").hidden = true;
      await showProblems();
    }
  }
}

function buildThumbs() {
  thumbUrls.forEach(URL.revokeObjectURL);
  thumbUrls = [];
  const mine = generation;
  $("thumbs").replaceChildren(
    ...doc!.page_sizes.map(([w, h], i) => {
      const img = el("img", { alt: `Page ${i + 1}` });
      const frame = el("span", { className: "frame" }, img);
      frame.style.aspectRatio = `${w} / ${h}`;
      const button = el("button", { className: "thumb", onclick: () => void goTo(i) }, frame, String(i + 1));
      whenVisible(button, () => {
        if (mine !== generation) return;
        api.render(i, 220).then((bytes) => {
          if (mine !== generation) return;
          img.src = URL.createObjectURL(new Blob([bytes], { type: "image/png" }));
          thumbUrls.push(img.src);
        }, () => (img.alt = "Page failed to render"));
      });
      return button;
    }),
  );
}

async function goTo(target: number) {
  if (!doc) return;
  page = Math.max(0, Math.min(doc.page_count - 1, target));
  await showPage();
}

async function showPage() {
  if (!doc) return;
  const mine = ++pageRequest;
  const [w, h] = doc.page_sizes[page];
  const sheet = $("sheet");
  sheet.style.width = `${w * zoom}px`;
  sheet.style.height = `${h * zoom}px`;
  $<HTMLInputElement>("pageno").value = String(page + 1);
  $("textlayer").replaceChildren();
  closeRegion();
  [...$("thumbs").children].forEach((c, i) => c.classList.toggle("current", i === page));
  $("thumbs").children[page]?.scrollIntoView({ block: "nearest" });

  try {
    const bytes = await api.render(page, Math.round(w * zoom * devicePixelRatio));
    if (mine !== pageRequest) return;
    URL.revokeObjectURL(pageUrl);
    pageUrl = URL.createObjectURL(new Blob([bytes], { type: "image/png" }));
    $<HTMLImageElement>("pageimg").src = pageUrl;
  } catch (e) {
    if (mine !== pageRequest) return;
    $<HTMLImageElement>("pageimg").removeAttribute("src");
    toast(`Page ${page + 1} could not be drawn: ${explain(e)}`);
    void showProblems();
  }
  if (panel.restricted) return;
  try {
    const data = await api.page(page);
    if (mine !== pageRequest) return;
    panel.current = data;
    drawTextLayer(data.words);
    if (!panel.hits && !panel.wholeDocument && panel.tab === "Text") panel.render();
  } catch (e) {
    toast(explain(e));
  }
}

/** Invisible, selectable words laid over the page image. */
function drawTextLayer(words: { text: string; rect: Rect }[]) {
  const layer = $("textlayer");
  const measure = document.createElement("canvas").getContext("2d")!;
  layer.replaceChildren(
    ...words.map(({ text, rect }, i) => {
      const height = (rect.y1 - rect.y0) * zoom;
      const next = words[i + 1];
      const sameLine = next && Math.abs(next.rect.y0 - rect.y0) < (rect.y1 - rect.y0) / 2;
      const span = el("span", { textContent: text + (sameLine ? " " : "\n") });
      span.style.left = `${rect.x0 * zoom}px`;
      span.style.top = `${rect.y0 * zoom}px`;
      span.style.fontSize = `${height}px`;
      measure.font = `${height}px sans-serif`;
      const natural = measure.measureText(text).width;
      if (natural > 0) span.style.transform = `scaleX(${((rect.x1 - rect.x0) * zoom) / natural})`;
      return span;
    }),
  );
}

// Region selection
let dragFrom: { x: number; y: number } | null = null;

function closeRegion() {
  region = null;
  $("box").hidden = true;
  $("regionmenu").hidden = true;
}

function setRegionMode(on: boolean) {
  $("region").setAttribute("aria-pressed", String(on));
  $("sheet").classList.toggle("selecting", on);
  if (!on) closeRegion();
}

const regionMode = () => $("region").getAttribute("aria-pressed") === "true";

function point(e: PointerEvent) {
  const r = $("sheet").getBoundingClientRect();
  return { x: Math.max(0, Math.min(r.width, e.clientX - r.left)), y: Math.max(0, Math.min(r.height, e.clientY - r.top)) };
}

$("sheet").addEventListener("pointerdown", (e) => {
  if (!regionMode() || e.button !== 0) return;
  closeRegion();
  dragFrom = point(e);
  $("sheet").setPointerCapture(e.pointerId);
  e.preventDefault();
});
$("sheet").addEventListener("pointermove", (e) => {
  if (!dragFrom) return;
  const to = point(e);
  const box = $("box");
  box.hidden = false;
  box.style.left = `${Math.min(dragFrom.x, to.x)}px`;
  box.style.top = `${Math.min(dragFrom.y, to.y)}px`;
  box.style.width = `${Math.abs(to.x - dragFrom.x)}px`;
  box.style.height = `${Math.abs(to.y - dragFrom.y)}px`;
});
$("sheet").addEventListener("pointerup", (e) => {
  if (!dragFrom) return;
  const from = dragFrom;
  const to = point(e);
  dragFrom = null;
  if (Math.abs(to.x - from.x) < 4 || Math.abs(to.y - from.y) < 4) return closeRegion();
  region = { x0: Math.min(from.x, to.x) / zoom, y0: Math.min(from.y, to.y) / zoom, x1: Math.max(from.x, to.x) / zoom, y1: Math.max(from.y, to.y) / zoom };
  $("regionmenu").hidden = false;
});
$("regionmenu").addEventListener("click", (e) => {
  const action = (e.target as HTMLElement).dataset.act;
  if (!action || !region) return;
  if (action === "close") return closeRegion();
  if (action === "copy") report(api.copyRegion(page, region), "Region copied");
  if (action === "save") report(api.saveRegion(page, region), "Region saved");
  if (action === "table") {
    report(
      api.tableIn(page, region).then(async (table) => {
        panel.current = await api.page(page);
        panel.data = await api.results();
        panel.show("Tables");
        return table;
      }),
      "Table added",
    );
  }
});

function copySelected() {
  const items = selection.items();
  if (!items.length) return toast("Tick the items you want first.");
  report(api.copy(items), "Copied");
}

async function exportItems(all: boolean) {
  if (!doc) return;
  if (all && !complete && !panel.restricted) {
    const mine = generation;
    toast("Extracting the whole document before exporting…");
    await extract();
    if (mine !== generation) return;
    if (!complete) return toast("Export all was stopped: not every page has been extracted.");
  }
  const items = all ? [] : selection.items();
  if (!all && !items.length) return toast("Tick the items you want first.");
  report(api.export(items, $<HTMLSelectElement>("format").value), "Exported");
}

async function runSearch(query: string) {
  if (!doc || !query.trim()) return panel.show();
  try {
    const list = await api.search(query);
    panel.hits = { query, list, partial: !complete };
    panel.render();
  } catch (e) {
    toast(explain(e));
  }
}

function setZoom(factor: number) {
  zoom = Math.max(0.4, Math.min(5, zoom * factor));
  void showPage();
}

$("open").onclick = () => void choose();
$("openbig").onclick = () => void choose();

function setExportMenu(open: boolean) {
  $("exportmenu").hidden = !open;
  $("exportbtn").setAttribute("aria-expanded", String(open));
}
$("exportbtn").onclick = () => setExportMenu($("exportmenu").hidden);
window.addEventListener("pointerdown", (e) => {
  if (!(e.target as Element).closest("#exportmenu, #exportbtn, #selexport")) setExportMenu(false);
});
window.addEventListener("keydown", (e) => e.key === "Escape" && setExportMenu(false));
$("selclear").onclick = () => selection.clear();
selection.onChange = (count) => {
  $("selbar").hidden = count === 0;
  $<HTMLButtonElement>("exportsel").disabled = count === 0;
  $("selcount").textContent = `${count} selected`;
};
$("prev").onclick = () => void goTo(page - 1);
$("next").onclick = () => void goTo(page + 1);
$("zoomin").onclick = () => setZoom(1.2);
$("zoomout").onclick = () => setZoom(1 / 1.2);
$("region").onclick = () => setRegionMode(!regionMode());
$("cancel").onclick = () => void api.cancel();
$("problems").onclick = () => panel.show("Other");
$("copysel").onclick = copySelected;
$("exportsel").onclick = () => {
  setExportMenu(false);
  void exportItems(false);
};
$("selexport").onclick = () => setExportMenu(true);
$("exportall").onclick = () => {
  setExportMenu(false);
  void exportItems(true);
};
$("ocr").onclick = () => {
  if (!doc) return;
  const target = page;
  toast("Recognizing text…");
  report(
    api.page(target, true).then(async (data) => {
      if (target === page) {
        panel.current = data;
        drawTextLayer(data.words);
      }
      panel.data = await api.results();
      panel.show("Text");
    }),
    "OCR finished",
  );
};
$<HTMLInputElement>("pageno").onchange = (e) => void goTo((Number((e.target as HTMLInputElement).value) || 1) - 1);
$<HTMLInputElement>("search").onkeydown = (e) => {
  if (e.key === "Enter") void runSearch((e.target as HTMLInputElement).value);
  if (e.key === "Escape") panel.show();
};
$("panel").addEventListener("click", async (e) => {
  if ((e.target as HTMLElement).id !== "unlock") return;
  const password = await askPassword("Enter the owner password.");
  if (password !== null) await openPending(password);
});

const inField = (t: EventTarget | null) => t instanceof HTMLElement && (t.isContentEditable || t.matches("input:not([type=checkbox]), textarea, select"));

// Command on macOS, Control on Windows.
window.addEventListener("keydown", (e) => {
  const mod = MAC ? e.metaKey : e.ctrlKey;
  const k = e.key.toLowerCase();
  const run = (f: () => unknown) => {
    e.preventDefault();
    f();
  };
  if (mod && k === "o") return run(choose);
  if (mod && k === "f") return run(() => $<HTMLInputElement>("search").select());
  if (mod && k === "e") return run(() => void exportItems(!e.shiftKey));
  if (mod && (k === "=" || k === "+")) return run(() => setZoom(1.2));
  if (mod && k === "-") return run(() => setZoom(1 / 1.2));
  if (inField(e.target)) return;
  if (mod && k === "a") return run(() => selection.selectVisible());
  // Native copy wins while text is highlighted.
  if (mod && k === "c" && (getSelection()?.isCollapsed ?? true)) return run(copySelected);
  if (k === "escape") return run(() => (regionMode() ? setRegionMode(false) : selection.clear()));
  if (k === "pagedown" || k === "arrowright") return run(() => goTo(page + 1));
  if (k === "pageup" || k === "arrowleft") return run(() => goTo(page - 1));
});

// The webview must never navigate to a dropped file.
window.addEventListener("dragover", (e) => e.preventDefault());
window.addEventListener("drop", (e) => e.preventDefault());

void listen("file-chosen", () => void openPending());
void listen<[number, number]>("progress", ({ payload: [done, total] }) => {
  const bar = $<HTMLProgressElement>("bar");
  bar.max = total;
  bar.value = done;
  $("progresstext").textContent = `Page ${done} of ${total}`;
});

panel.render();
void openPending();
