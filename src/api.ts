import { invoke } from "@tauri-apps/api/core";

export interface Rect { x0: number; y0: number; x1: number; y1: number }
export interface Word { text: string; rect: Rect }
export interface ImageItem { id: string; page: number | null; ext: string; width: number; height: number; alpha: boolean; note: string }
export interface Table { page: number; rect: Rect; method: string; rows: string[][] }
export interface Failure { page: number | null; what: string; error: string }
export interface PageData {
  index: number; width: number; height: number; text: string; words: Word[];
  source: "none" | "pdf" | "ocr"; watermark: string; scanned: boolean; images: ImageItem[]; tables: Table[]; failures: Failure[];
}
export interface DocInfo {
  file_name: string; page_count: number; page_sizes: [number, number][];
  permissions: { encrypted: boolean; can_extract: boolean }; failures: Failure[];
}
export interface DocObjects {
  metadata: [string, string][]; xmp: string;
  bookmarks: { level: number; title: string; page: number | null; url: string | null }[];
  links: { page: number; url: string | null; target_page: number | null }[];
  annotations: { page: number; kind: string; author: string; contents: string; modified: string; is_reply: boolean }[];
  forms: { name: string; kind: string; value: string; options: string[] }[];
  attachments: { name: string; original_name: string; description: string; size: number }[];
  fonts: { name: string; kind: string; embedded: boolean; subset: boolean; encoding: string }[];
  signatures: { field: string; signer: string; date: string; reason: string; location: string; contact: string; format: string; covers_whole_file: boolean; status: string }[];
}
export interface Results { pages: PageData[]; orphans: ImageItem[]; objects: DocObjects | null; failures: Failure[] }
export interface ItemRef { kind: string; page?: number | null; index?: number | null }
export interface Summary { cancelled: boolean; pages_done: number; page_count: number; failures: Failure[] }
export interface Report { files: string[]; failures: Failure[]; missing_pages: number[] }
export interface Hit { page: number; snippet: string; ocr: boolean }

export const api = {
  chooseFile: () => invoke<boolean>("choose_file"),
  open: (password: string | null) => invoke<DocInfo | null>("open_document", { password }),
  render: (page: number, width: number) => invoke<ArrayBuffer>("render_page", { page, width }),
  page: (page: number, forceOcr = false) => invoke<PageData>("get_page", { page, forceOcr }),
  extractAll: () => invoke<Summary>("extract_all"),
  cancel: () => invoke<void>("cancel"),
  results: () => invoke<Results>("results"),
  failures: () => invoke<Failure[]>("failures"),
  imagePreview: (page: number | null, id: string) => invoke<ArrayBuffer>("image_preview", { page, id }),
  search: (query: string) => invoke<Hit[]>("search", { query }),
  tableIn: (page: number, rect: Rect) => invoke<Table>("table_in", { page, rect }),
  setTable: (page: number, index: number, rows: string[][]) => invoke<void>("set_table", { page, index, rows }),
  copy: (items: ItemRef[]) => invoke<{ missing_pages: number[] }>("copy_items", { items }),
  copyRegion: (page: number, rect: Rect) => invoke<void>("copy_region", { page, rect }),
  saveRegion: (page: number, rect: Rect) => invoke<string | null>("save_region", { page, rect }),
  export: (items: ItemRef[], format: string) => invoke<Report | null>("export_items", { items, format }),
};
