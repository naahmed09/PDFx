// The right-hand side: tabs, items, selection and search results.
import { api, type DocObjects, type Failure, type Hit, type ImageItem, type ItemRef, type PageData, type Results, type Table } from "./api";
import { el, whenVisible } from "./dom";

export const TABS = ["Text", "Images", "Tables", "Attachments", "Metadata", "Other"] as const;
export type Tab = (typeof TABS)[number];
const LABELS: Record<Tab, string> = { Text: "Text", Images: "Images", Tables: "Tables", Attachments: "Files", Metadata: "Info", Other: "More" };

export interface Host {
  currentPage(): number;
  goToPage(page: number): void;
  report(action: Promise<unknown>, done?: string): void;
}

const selected = new Map<string, ItemRef>();
const key = (r: ItemRef) => `${r.kind}|${r.page ?? "-"}|${r.index ?? "-"}`;

export const selection = {
  onChange: (_count: number) => {},
  items: (): ItemRef[] => [...selected.values()],
  clear() {
    selected.clear();
    document.querySelectorAll<HTMLInputElement>("#panel input.pick").forEach((b) => (b.checked = false));
    selection.onChange(0);
  },
  selectVisible() {
    document.querySelectorAll<HTMLInputElement>("#panel input.pick").forEach((b) => {
      if (!b.checked) b.click();
    });
  },
};

export class Panel {
  tab: Tab = "Text";
  wholeDocument = false;
  data: Results = { pages: [], orphans: [], objects: null, failures: [] };
  current: PageData | null = null;
  hits: { query: string; list: Hit[]; partial: boolean } | null = null;
  restricted = false;
  private urls: string[] = [];

  constructor(private root: HTMLElement, private tabBar: HTMLElement, private host: Host) {
    for (const name of TABS) {
      tabBar.append(el("button", { textContent: LABELS[name], role: "tab", onclick: () => this.show(name) }));
    }
  }

  reset() {
    selection.clear();
    this.data = { pages: [], orphans: [], objects: null, failures: [] };
    this.current = null;
    this.hits = null;
  }

  show(tab: Tab = this.tab) {
    this.tab = tab;
    this.hits = null;
    this.render();
  }

  render() {
    for (const b of this.tabBar.children) b.setAttribute("aria-selected", String(b.textContent === LABELS[this.tab] && !this.hits));
    this.urls.forEach(URL.revokeObjectURL);
    this.urls = [];
    this.root.replaceChildren();
    if (this.restricted) {
      this.root.append(
        el("p", {}, "This document does not permit copying or extraction. You can view it. If you have the owner password, reopen the file and enter it."),
        el("button", { textContent: "Enter owner password", id: "unlock" }),
      );
      return;
    }
    if (this.hits) return this.renderSearch();
    ({ Text: () => this.text(), Images: () => this.images(), Tables: () => this.tables(), Attachments: () => this.attachments(), Metadata: () => this.metadata(), Other: () => this.other() })[this.tab]();
  }

  private copyButton(refs: ItemRef[], label = "Copy") {
    return el("button", { textContent: label, disabled: refs.length === 0, onclick: () => this.host.report(api.copy(refs), "Copied") });
  }

  private pick(ref: ItemRef) {
    return el("input", {
      type: "checkbox",
      className: "pick",
      checked: selected.has(key(ref)),
      ariaLabel: "Select",
      onchange: (e: Event) => {
        if ((e.target as HTMLInputElement).checked) selected.set(key(ref), ref);
        else selected.delete(key(ref));
        selection.onChange(selected.size);
      },
    });
  }

  private item(ref: ItemRef, title: string | Node, ...body: (Node | string)[]) {
    return el("div", { className: "item" }, el("div", { className: "head" }, this.pick(ref), el("span", { className: "title" }, title), this.copyButton([ref])), ...body);
  }

  private empty(what: string) {
    this.root.append(el("p", { className: "muted blank", textContent: what }));
  }

  private pages(): PageData[] {
    const byIndex = new Map(this.data.pages.map((p) => [p.index, p]));
    if (this.current) byIndex.set(this.current.index, this.current);
    return [...byIndex.values()].sort((a, b) => a.index - b.index);
  }

  private text() {
    const toggle = el("input", {
      type: "checkbox",
      id: "whole",
      checked: this.wholeDocument,
      onchange: () => {
        this.wholeDocument = !this.wholeDocument;
        this.render();
      },
    });
    const pages = this.wholeDocument ? this.pages() : this.current ? [this.current] : [];
    const refs: ItemRef[] = this.wholeDocument ? [{ kind: "text" }] : pages.map((p) => ({ kind: "text", page: p.index, index: 0 }));
    this.root.append(el("div", { className: "actions" }, el("label", {}, toggle, " All pages"), this.copyButton(pages.length ? refs : [], "Copy all")));
    if (!pages.length) return this.empty("No text yet.");
    for (const p of pages) {
      const title = el("span", {}, `Page ${p.index + 1} `);
      if (p.source === "ocr") title.append(el("span", { className: "badge", textContent: "OCR output" }));
      const note = p.watermark ? [el("div", { className: "muted", textContent: `Watermark left out: ${p.watermark}` })] : [];
      this.root.append(this.item({ kind: "text", page: p.index, index: 0 }, title, ...note, el("pre", { textContent: p.text || "(no text found)" })));
    }
  }

  private images() {
    const all: { img: ImageItem; ref: ItemRef }[] = [];
    for (const p of this.pages()) p.images.forEach((img, i) => all.push({ img, ref: { kind: "image", page: p.index, index: i } }));
    this.data.orphans.forEach((img, i) => all.push({ img, ref: { kind: "image", page: null, index: i } }));
    this.root.append(el("div", { className: "actions" }, this.copyButton(all.length ? [{ kind: "image" }] : [], "Copy all")));
    if (!all.length) return this.empty("No embedded images found.");
    const grid = el("div", { className: "grid" });
    for (const { img, ref } of all) {
      const preview = el("img", { className: "preview", alt: `Image ${img.width} by ${img.height}` });
      whenVisible(preview, () => {
        api.imagePreview(img.page, img.id).then((bytes) => {
          preview.src = URL.createObjectURL(new Blob([bytes]));
          this.urls.push(preview.src);
        }, () => (preview.alt = "Preview unavailable"));
      });
      const where = img.page === null ? "Not on a page" : `Page ${img.page + 1}`;
      const details = `${img.width}×${img.height} ${img.ext.toUpperCase()}${img.alpha ? ", transparent" : ""}`;
      const save = el("button", { textContent: "Save", onclick: () => this.host.report(api.export([ref], "original"), "Saved") });
      grid.append(this.item(ref, where, preview, el("div", { className: "muted", textContent: details, title: img.note }), el("div", { className: "foot" }, save)));
    }
    this.root.append(grid);
  }

  private tables() {
    const all = this.pages().flatMap((p) => p.tables.map((t, i) => ({ t, i })));
    this.root.append(el("div", { className: "actions" }, this.copyButton(all.length ? [{ kind: "table" }] : [], "Copy all")));
    if (!all.length) return this.empty("No tables detected. Use “Select area”, drag around a table and choose “Detect table”.");
    for (const { t, i } of all) this.root.append(this.tableEditor(t, i));
  }

  private tableEditor(table: Table, index: number) {
    const ref: ItemRef = { kind: "table", page: table.page, index };
    const grid = el("table");
    let focus = { row: 0, col: 0 };
    const save = () => this.host.report(api.setTable(table.page, index, table.rows));
    const draw = () => {
      grid.replaceChildren(
        ...table.rows.map((cells, r) =>
          el("tr", {}, ...cells.map((value, c) =>
            el("td", {
              textContent: value,
              contentEditable: "true",
              onfocus: () => (focus = { row: r, col: c }),
              onblur: (e: Event) => {
                const next = (e.target as HTMLElement).innerText.replace(/\n$/, "");
                if (next !== table.rows[r]?.[c]) {
                  table.rows[r][c] = next;
                  save();
                }
              },
            }))),
        ),
      );
    };
    const edit = (label: string, change: (row: number, col: number) => void) =>
      el("button", {
        textContent: label,
        // Keeps the focused cell while the button is pressed.
        onmousedown: (e: Event) => e.preventDefault(),
        onclick: () => {
          (document.activeElement as HTMLElement | null)?.blur();
          const row = Math.min(focus.row, table.rows.length - 1);
          change(row, Math.min(focus.col, (table.rows[row]?.length ?? 1) - 1));
          draw();
          save();
        },
      });
    const join = (a: string, b: string) => [a, b].filter(Boolean).join(" ");
    const tools = el(
      "div",
      { className: "actions" },
      edit("+ Row", (r) => table.rows.splice(r + 1, 0, table.rows[r].map(() => ""))),
      edit("+ Column", (_, c) => table.rows.forEach((row) => row.splice(c + 1, 0, ""))),
      edit("Delete row", (r) => table.rows.length > 1 && table.rows.splice(r, 1)),
      edit("Delete column", (_, c) => table.rows[0].length > 1 && table.rows.forEach((row) => row.splice(c, 1))),
      edit("Merge right", (r, c) => {
        if (c + 1 < table.rows[r].length) table.rows.forEach((row) => row.splice(c, 2, join(row[c], row[c + 1])));
      }),
      edit("Merge down", (r) => {
        if (r + 1 < table.rows.length) table.rows.splice(r, 2, table.rows[r].map((v, c) => join(v, table.rows[r + 1][c])));
      }),
    );
    draw();
    const title = el("span", { textContent: `Page ${table.page + 1}, ${table.method}`, onclick: () => this.host.goToPage(table.page) });
    return this.item(ref, title, el("div", { className: "tablewrap" }, grid), el("details", {}, el("summary", { textContent: "Fix rows and columns" }), tools));
  }

  private attachments() {
    const list = this.data.objects?.attachments ?? [];
    this.root.append(el("div", { className: "actions" }, this.copyButton(list.length ? [{ kind: "attachment" }] : [], "Copy all")));
    if (!list.length) return this.empty("No embedded files.");
    list.forEach((a, i) => {
      const ref: ItemRef = { kind: "attachment", index: i };
      const renamed = a.name !== a.original_name ? ` (stored in the PDF as “${a.original_name}”)` : "";
      const save = el("button", { textContent: "Save", onclick: () => this.host.report(api.export([ref], "original"), "Saved. The file was not opened.") });
      this.root.append(this.item(ref, a.name, el("div", { className: "muted", textContent: `${a.size.toLocaleString()} bytes${renamed} ${a.description}` }), el("div", { className: "foot" }, save)));
    });
  }

  private section(title: string, kind: string, rows: { text: string; page?: number | null; indent?: number }[]) {
    this.root.append(el("h3", { textContent: `${title} (${rows.length})` }));
    if (!rows.length) return;
    this.root.append(el("div", { className: "actions" }, this.copyButton([{ kind }], "Copy all")));
    rows.forEach((row, index) => {
      const label = el("span", { textContent: row.text });
      if (row.indent) label.style.paddingLeft = `${row.indent * 12}px`;
      if (row.page !== undefined && row.page !== null) {
        const page = row.page;
        label.onclick = () => this.host.goToPage(page);
      }
      this.root.append(this.item({ kind, index }, label));
    });
  }

  private metadata() {
    const o = this.data.objects;
    if (!o) return this.empty("Not extracted yet.");
    const rows = o.metadata.map(([k, v]) => ({ text: `${k}: ${v}` }));
    if (o.xmp) rows.push({ text: `XMP: ${o.xmp}` });
    this.section("Metadata", "metadata", rows);
  }

  private other() {
    const o: DocObjects | null = this.data.objects;
    this.problems(this.data.failures);
    if (!o) return this.empty("Not extracted yet.");
    const at = (p: number | null) => (p === null ? "" : `, page ${p + 1}`);
    this.section("Bookmarks", "bookmarks", o.bookmarks.map((b) => ({ text: `${b.title}${at(b.page)}${b.url ? ` → ${b.url}` : ""}`, page: b.page, indent: b.level })));
    // A link is only ever shown and copied. Nothing here opens it.
    this.section("Links", "links", o.links.map((l) => ({ text: l.url ?? (l.target_page === null ? "(unresolved)" : `Page ${l.target_page + 1}`) })));
    this.section("Annotations and comments", "annotations", o.annotations.map((a) => ({ text: `${a.is_reply ? "Reply" : a.kind}, page ${a.page + 1}${a.author ? `, ${a.author}` : ""}: ${a.contents}`, page: a.page })));
    this.section("Form fields", "forms", o.forms.map((f) => ({ text: `${f.name} (${f.kind}): ${f.value}` })));
    this.section("Fonts", "fonts", o.fonts.map((f) => ({ text: `${f.name}, ${f.kind}, ${f.embedded ? "embedded" : "not embedded"}${f.subset ? ", subset" : ""} ${f.encoding}` })));
    this.section("Signatures", "signatures", o.signatures.map((s) => ({ text: `${s.field}: ${s.signer || "unknown signer"} ${s.date} ${s.reason} ${s.location}. ${s.status}. ${s.covers_whole_file ? "Covers the whole file." : "Does not cover the whole file."}` })));
  }

  private problems(list: Failure[]) {
    if (!list.length) return;
    this.root.append(el("h3", { textContent: `Problems (${list.length})` }));
    for (const f of list) {
      const where = f.page === null ? "Document" : `Page ${f.page + 1}`;
      this.root.append(el("div", { className: "item", textContent: `${where}: ${f.what}. ${f.error}` }));
    }
  }

  private renderSearch() {
    const { query, list, partial } = this.hits!;
    const close = el("button", { textContent: "Close results", onclick: () => this.show() });
    this.root.append(el("div", { className: "actions" }, el("strong", { textContent: `${list.length} matches for “${query}”` }), close));
    if (partial) this.root.append(el("p", { className: "badge", textContent: "Not every page has been extracted yet, so some matches may be missing." }))
    for (const hit of list) {
      const head = el("strong", { textContent: `Page ${hit.page + 1}` });
      const item = el("div", { className: "item", onclick: () => this.host.goToPage(hit.page) }, head);
      if (hit.ocr) item.append(" ", el("span", { className: "badge", textContent: "OCR" }));
      item.append(el("div", { textContent: hit.snippet }));
      this.root.append(item);
    }
  }
}
